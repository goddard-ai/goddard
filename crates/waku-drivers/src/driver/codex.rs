//! Codex app-server transport.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, LazyLock, Weak};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, anyhow};
use base64::Engine as _;
use crossbeam_channel::{Sender, bounded, unbounded};
use parking_lot::{Condvar, Mutex};
use serde_json::{Value, json};
#[cfg(test)]
use uuid::Uuid;

use super::computer_use as computer_use_runtime;
use crate::driver::{
    AgentSurfaceDelivery, DriverControl, DriverEventSender, DriverEventSink, DriverStartOptions,
    SessionOptions,
};
use crate::model::{
    ActivityItem, ActivityKind, BackgroundWorkEvent, BackgroundWorkItem, BackgroundWorkKey,
    BackgroundWorkKind, BackgroundWorkStatus, DriverEvent, GoalOperation, PermissionOption,
    ProviderResumeCursor, RuntimeMode, ThreadGoal, ThreadGoalStatus, UserInputAnswer,
    UserInputOption, UserInputQuestion, unix_time_millis,
};

const DISABLE_EXTERNAL_COMPUTER_USE_PLUGIN: &str =
    "plugins.computer-use@openai-bundled.enabled=false";
// Codex only resolves plugin enablement from user/profile config layers, so a
// process-local `-c` plugin override cannot suppress its bundled capabilities.
// `mcp_servers.*` overrides do apply from `-c`, verified on Codex 0.159.
const DISABLE_EXTERNAL_COMPUTER_USE_MCP_COMMAND: &str =
    "mcp_servers.computer-use.command=\"/usr/bin/true\"";
const DISABLE_EXTERNAL_COMPUTER_USE_MCP: &str = "mcp_servers.computer-use.enabled=false";
const DISABLE_EXTERNAL_COMPUTER_USE_SKILL: &str =
    r#"skills.config=[{name="computer-use:computer-use",enabled=false}]"#;
// Codex validates MCP transport fields even for disabled servers, so the
// override needs a valid stdio command before disabling the bundled server.
const DISABLE_CODEX_NODE_REPL_COMMAND: &str = "mcp_servers.node_repl.command=\"/usr/bin/true\"";
const DISABLE_CODEX_NODE_REPL: &str = "mcp_servers.node_repl.enabled=false";
const DISABLE_CODEX_CUA_REPL_COMMAND: &str = "mcp_servers.cua_repl.command=\"/usr/bin/true\"";
const DISABLE_CODEX_CUA_REPL: &str = "mcp_servers.cua_repl.enabled=false";

enum CommandMessage {
    Prompt(String),
    Steer(String),
    Compact,
    Cancel,
    Respond {
        request_id: String,
        option_id: String,
    },
    RespondUserInput {
        request_id: String,
        answers: Vec<UserInputAnswer>,
    },
    Rollback {
        turns: usize,
        response: Sender<Result<(), String>>,
    },
    RollbackPage {
        thread_id: String,
        cursor: Option<String>,
        remaining: usize,
        total_turns: usize,
        response: Sender<Result<(), String>>,
    },
    RollbackRevert {
        thread_id: String,
        before_turn_id: String,
        turns: usize,
        response: Sender<Result<(), String>>,
    },
    PrepareFork {
        turns_to_remove: usize,
        response: Sender<Result<(String, String), String>>,
    },
    Options(SessionOptions),
    Goal(GoalOperation),
    ReloadMcpServers,
    RefreshBackgroundWork,
    StopBackgroundWork {
        key: BackgroundWorkKey,
        control_id: String,
    },
    GeneratedTitle(String),
    /// Headless teardown: `thread/delete` the native thread. The sender
    /// acknowledges whichever response settles the request so the caller is
    /// not racing the app-server's exit.
    DeleteThread {
        done: Sender<()>,
    },
    /// The `thread/archive` fallback for app-servers that predate
    /// `thread/delete` — the thread leaves `thread/list` either way.
    ArchiveThread {
        done: Sender<()>,
    },
    Shutdown,
}

/// A `thread/delete`/`thread/archive` request awaiting its response.
/// `retried` marks the archive fallback so a second failure acknowledges
/// instead of looping.
struct PendingThreadRemoval {
    done: Sender<()>,
    retried: bool,
}

enum PendingRollback {
    Legacy {
        turns: usize,
        response: Sender<Result<(), String>>,
    },
    Page {
        thread_id: String,
        remaining: usize,
        total_turns: usize,
        response: Sender<Result<(), String>>,
    },
    Revert {
        turns: usize,
        response: Sender<Result<(), String>>,
    },
}

impl PendingRollback {
    fn rollback_response(self) -> Sender<Result<(), String>> {
        match self {
            Self::Legacy { response, .. }
            | Self::Page { response, .. }
            | Self::Revert { response, .. } => response,
        }
    }
}

struct CodexTitleRequest {
    prompt: String,
}

struct CodexTitleGeneration {
    enabled: bool,
    launched: bool,
    pending: Option<CodexTitleRequest>,
}

#[derive(Default)]
struct BackgroundRpcState {
    lists: HashSet<u64>,
    stops: HashMap<u64, BackgroundWorkKey>,
    unsupported: bool,
}

enum PendingBackgroundRpc {
    List,
    Stop(BackgroundWorkKey),
}

/// Goddard-originated `thread/goal/*` requests awaiting their responses, plus
/// whether this Codex build answered the initial probe with "method not
/// found" — older app-servers have no goal API and should stay quiet.
#[derive(Default)]
struct GoalRpcState {
    pending: HashMap<u64, PendingGoalRpc>,
    unsupported: bool,
}

enum PendingGoalRpc {
    /// `thread/goal/get`. The automatic post-connect probe is `quiet`: its
    /// failure classifies support without surfacing an error.
    Get {
        quiet: bool,
    },
    Set,
    Clear,
    /// The clear half of a replace. Success chains the held set through the
    /// writer so the new objective starts with fresh accounting.
    ClearThenSet {
        objective: Option<String>,
        status: Option<ThreadGoalStatus>,
    },
}

impl BackgroundRpcState {
    fn take(&mut self, id: u64) -> Option<PendingBackgroundRpc> {
        if self.lists.remove(&id) {
            Some(PendingBackgroundRpc::List)
        } else {
            self.stops.remove(&id).map(PendingBackgroundRpc::Stop)
        }
    }
}

pub struct CodexDriver {
    commands: Sender<CommandMessage>,
    process_shutdown: Sender<()>,
    thread_lease: Arc<CodexThreadLease>,
    binary: PathBuf,
    cwd: PathBuf,
    mode: RuntimeMode,
    employee: bool,
    computer_use: Option<computer_use_runtime::ComputerUseRuntime>,
    announced_agent_surface: bool,
    ephemeral: bool,
}

#[derive(Default)]
struct CodexThreadLeaseState {
    closing: bool,
    exited: bool,
}

/// A removed daemon runtime can still have a live app-server while its
/// detached teardown closes stdin. Keep its native thread reserved until the
/// process actually exits, including after the runtime leaves the map.
struct CodexThreadLease {
    state: Mutex<CodexThreadLeaseState>,
    exited: Condvar,
    claimed_ids: Mutex<Vec<String>>,
}

static CODEX_THREAD_LEASES: LazyLock<Mutex<HashMap<String, Weak<CodexThreadLease>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

impl CodexThreadLease {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(CodexThreadLeaseState::default()),
            exited: Condvar::new(),
            claimed_ids: Mutex::new(Vec::new()),
        })
    }

    fn claim(self: &Arc<Self>, thread_id: &str) -> anyhow::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let previous = {
                let mut leases = CODEX_THREAD_LEASES.lock();
                match leases.get(thread_id).and_then(Weak::upgrade) {
                    None => {
                        leases.insert(thread_id.to_owned(), Arc::downgrade(self));
                        self.claimed_ids.lock().push(thread_id.to_owned());
                        return Ok(());
                    }
                    Some(previous) if Arc::ptr_eq(&previous, self) => return Ok(()),
                    Some(previous) => previous,
                }
            };
            let mut state = previous.state.lock();
            if !state.closing && !state.exited {
                anyhow::bail!("Codex thread {thread_id} already has a live Goddard runtime");
            }
            while !state.exited {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero()
                    || previous.exited.wait_for(&mut state, remaining).timed_out() && !state.exited
                {
                    anyhow::bail!(
                        "timed out waiting for Goddard's previous Codex writer for thread {thread_id} to exit"
                    );
                }
            }
            drop(state);
            let mut leases = CODEX_THREAD_LEASES.lock();
            if leases
                .get(thread_id)
                .and_then(Weak::upgrade)
                .is_some_and(|current| Arc::ptr_eq(&current, &previous))
            {
                leases.insert(thread_id.to_owned(), Arc::downgrade(self));
                self.claimed_ids.lock().push(thread_id.to_owned());
                return Ok(());
            }
        }
    }

    fn close(&self) {
        self.state.lock().closing = true;
    }

    fn process_exited(self: &Arc<Self>) {
        let claimed_ids = std::mem::take(&mut *self.claimed_ids.lock());
        let mut leases = CODEX_THREAD_LEASES.lock();
        for thread_id in claimed_ids {
            if leases
                .get(&thread_id)
                .and_then(Weak::upgrade)
                .is_some_and(|current| Arc::ptr_eq(&current, self))
            {
                leases.remove(&thread_id);
            }
        }
        drop(leases);
        self.state.lock().exited = true;
        self.exited.notify_all();
    }
}

/// Register Goddard's long-lived QuickJS MCP server and keep the raw native helper
/// private behind its built-in `cua` object. Codex sees only the compact
/// `js` / `js_reset` execution surface.
fn configure_computer_use_command(
    command: &mut Command,
    computer_use_enabled: bool,
    servers: &[super::McpServerSpec],
) {
    // Sessions inherit the user's interactive Codex config, including the
    // desktop app's bundled REPL servers: `node_repl` from `[mcp_servers]` in
    // config.toml and `cua_repl` from the enabled unified-computer-use plugin.
    // Both spawn binaries inside ChatGPT.app, so on hosts without the desktop
    // app every thread logs an MCP startup failure. `-c mcp_servers.*.enabled`
    // suppresses startup entirely (verified on Codex 0.159) — unlike plugin
    // enablement, which still only resolves from user/profile config layers.
    command
        .arg("-c")
        .arg(DISABLE_CODEX_NODE_REPL_COMMAND)
        .arg("-c")
        .arg(DISABLE_CODEX_NODE_REPL)
        .arg("-c")
        .arg(DISABLE_CODEX_CUA_REPL_COMMAND)
        .arg("-c")
        .arg(DISABLE_CODEX_CUA_REPL);
    if computer_use_enabled {
        command
            .arg("-c")
            .arg(DISABLE_EXTERNAL_COMPUTER_USE_PLUGIN)
            .arg("-c")
            .arg(DISABLE_EXTERNAL_COMPUTER_USE_MCP_COMMAND)
            .arg("-c")
            .arg(DISABLE_EXTERNAL_COMPUTER_USE_MCP)
            .arg("-c")
            .arg(DISABLE_EXTERNAL_COMPUTER_USE_SKILL);
    }
    for server in servers {
        if !server.http_access_denied()
            && let Some((_, _, token)) = server.http_parts()
        {
            command.env("GODDARD_MCP_PROXY_TOKEN", token);
        }
        command.args(crate::integrations::deliver::codex_config_args(server));
    }
}

struct ThreadAdmission {
    read_only: bool,
    investigation: bool,
    reply: Sender<anyhow::Result<String>>,
    still_authorized: Option<Box<dyn Fn() -> bool + Send>>,
}

impl CodexDriver {
    pub fn start(options: DriverStartOptions, events: DriverEventSender) -> anyhow::Result<Self> {
        Self::open(options, events, None)
    }

    // Employee admission owns this handle until the *response* to thread/start
    // or thread/resume confirms the policy. A thread id notification alone
    // does not release any prompt, including a recovered plan delivery.
    pub(super) fn start_employee(
        options: DriverStartOptions,
        events: DriverEventSender,
        read_only: bool,
        still_authorized: Box<dyn Fn() -> bool + Send>,
    ) -> anyhow::Result<(Self, String)> {
        anyhow::ensure!(
            options.mode == RuntimeMode::Auto && options.sandbox.is_none(),
            "Employee requires local Auto"
        );
        let (tx, rx) = bounded(1);
        let driver = Self::open(
            options,
            events,
            Some(ThreadAdmission {
                read_only,
                reply: tx,
                investigation: false,
                still_authorized: Some(still_authorized),
            }),
        )?;
        let effort = rx
            .recv_timeout(Duration::from_secs(15))
            .context("Cannot verify Auto. Reconnect Codex and retry. No employee prompt sent")??;
        Ok((driver, effort))
    }

    pub(super) fn start_investigation(
        mut options: DriverStartOptions,
        events: DriverEventSender,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            options.sandbox.is_none(),
            "Investigation requires local Codex"
        );
        options.mode = RuntimeMode::Ask;
        // Saved cursors can come from an older, less restricted launch.
        options.provider_cursor = None;
        options.computer_use_enabled = false;
        options.computer_use_runtime = None;
        options.subagents = None;
        options.mcp_servers.clear();
        let (reply, confirmed) = bounded(1);
        let driver = Self::open(
            options,
            events,
            Some(ThreadAdmission {
                read_only: true,
                investigation: true,
                reply,
                still_authorized: None,
            }),
        )?;
        confirmed.recv_timeout(Duration::from_secs(15)).context(
            "Codex did not confirm read-only access. The investigation prompt was not sent",
        )??;
        Ok(driver)
    }

    fn open(
        options: DriverStartOptions,
        events: DriverEventSender,
        admission: Option<ThreadAdmission>,
    ) -> anyhow::Result<Self> {
        let investigation = admission.as_ref().is_some_and(|check| check.investigation);
        let employee = admission.is_some() && !investigation;
        let read_only = admission
            .as_ref()
            .is_some_and(|admission| admission.read_only);
        let (mut check, still_authorized) = match admission {
            Some(admission) => (
                Some((
                    admission.reply,
                    options.cwd.clone(),
                    options.model.clone(),
                    options.reasoning_effort.clone(),
                )),
                admission.still_authorized,
            ),
            None => (None, None),
        };
        let DriverStartOptions {
            binary,
            cwd,
            mode,
            model,
            reasoning_effort,
            service_tier,
            context_window: _,
            agent_preset: _,
            computer_use_enabled,
            computer_use_runtime,
            agent,
            read_own_transcript: _,
            subagents,
            mcp_servers,
            http_mcp_capability_recorder: _,
            provider_cursor,
            eval: _,
            sandbox,
            allow_model_fallback: _,
            ephemeral,
        } = options;
        let provider_session_id = match provider_cursor {
            Some(ProviderResumeCursor::Codex { thread_id }) => Some(thread_id),
            Some(cursor) => {
                return Err(anyhow!(
                    "cannot resume Codex from a {} cursor",
                    cursor.provider().display_name()
                ));
            }
            None => None,
        };
        let thread_lease = CodexThreadLease::new();
        if let Some(thread_id) = provider_session_id.as_deref() {
            thread_lease.claim(thread_id)?;
        }
        let computer_use = computer_use_runtime::ComputerUseRuntime::for_launch(
            computer_use_enabled,
            computer_use_runtime,
            events.clone(),
        )?;

        let computer_use_skill_root = computer_use.as_ref().and_then(|runtime| {
            runtime
                .config
                .skill_path
                .parent()
                .and_then(Path::parent)
                .map(Path::to_path_buf)
        });
        let computer_use_hint = computer_use
            .as_ref()
            .map(|runtime| super::computer_use::hint(&runtime.config.skill_path));
        let announce_computer_use = computer_use.is_some();
        let title_binary = binary.clone();
        let title_cwd = cwd.clone();
        let title_sandbox = sandbox.clone();
        let mut command = crate::command_env::command(&binary);
        command.args(["app-server", "--listen", "stdio://"]);
        if employee {
            command.args([
                "-c",
                "features.multi_agent=false",
                "-c",
                "sandbox_workspace_write.writable_roots=[]",
            ]);
        }
        if investigation {
            let home = std::env::var_os("CODEX_HOME")
                .filter(|path| !path.is_empty())
                .map(std::path::PathBuf::from)
                .or_else(|| dirs::home_dir().map(|home| home.join(".codex")));
            if let Some(home) = home {
                disable_investigation_servers(command.command_mut(), &home.join("config.toml"))?;
            }
            for feature in INVESTIGATION_DISABLED_FEATURES {
                command.arg("-c").arg(format!("features.{feature}=false"));
            }
            command.args(["-c", "web_search=\"disabled\""]);
        } else {
            configure_computer_use_command(
                command.command_mut(),
                announce_computer_use,
                &mcp_servers,
            );
        }
        if let Some(agent) = &agent {
            crate::command_env::apply_agent_environment(command.command_mut(), agent);
            if mcp_servers.iter().any(|server| {
                matches!(
                    server,
                    super::McpServerSpec::Stdio { name, command, args, .. }
                        if name == "goddard_workspace" && *command == agent.cli_path
                            && args.as_slice() == ["__workspace-mcp"]
                )
            }) {
                // Replace the whole entry so inherited MCP settings cannot redirect
                // the credential. Pass only environment names on the command line.
                let cli = toml::Value::String(agent.cli_path.display().to_string());
                command.arg("-c").arg(format!(
                    "mcp_servers.goddard_workspace={{command={cli}, args=[\"__workspace-mcp\"], enabled=true, env_vars=[\"GODDARD_AGENT_TOKEN\",\"GODDARD_DAEMON_ADDRESS\",\"GODDARD_TASK_ID\"]}}"
                ));
            }
        }
        // `goddard-agent` is on PATH but nothing else tells the model it
        // exists — `thread/start`'s developer instructions are this
        // provider's announcement channel. A resumed thread keeps the
        // instructions of its original start, so a session that predates
        // the surface learns it through first-prompt context instead.
        let agent_instruction = agent
            .as_ref()
            .map(|env| crate::agent::surface_instruction("goddard-agent", &env.scope()));
        let announced_agent_surface = agent.is_some() && provider_session_id.is_none();
        // Inside the guest the VM dying with the session is the teardown
        // guarantee the host-side guardian script provides locally.
        let mut command = if sandbox.is_some() {
            command.into_inner()
        } else {
            crate::command_env::guard_command(command.into_inner())
        };
        let command = command
            .current_dir(&cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = crate::sandbox::spawn(command, sandbox.as_ref())
            .context("failed to start `codex app-server`")?;
        events
            .record_process(child.host_pid())
            .context("could not register Codex process")?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("Codex stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("Codex stdout unavailable"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| anyhow!("Codex stderr unavailable"))?;
        let (commands, command_rx) = unbounded();
        let (process_shutdown, process_shutdown_rx) = bounded(1);
        let thread_id = Arc::new(Mutex::new(None::<String>));
        let paginated_history = Arc::new(Mutex::new(false));
        let turn_id = Arc::new(Mutex::new(None::<String>));
        let turn_ids = Arc::new(Mutex::new(Vec::<String>::new()));
        let pending_rollbacks = Arc::new(Mutex::new(HashMap::<u64, PendingRollback>::new()));
        let pending_steers = Arc::new(Mutex::new(HashMap::<u64, String>::new()));
        let pending_removals = Arc::new(Mutex::new(HashMap::<u64, PendingThreadRemoval>::new()));
        let background_rpcs = Arc::new(Mutex::new(BackgroundRpcState::default()));
        let goal_rpcs = Arc::new(Mutex::new(GoalRpcState::default()));
        let title_generation = Arc::new(Mutex::new(CodexTitleGeneration {
            // An ephemeral thread has no transcript row a title could label,
            // and naming one is a persisted-thread operation anyway.
            enabled: provider_session_id.is_none() && !ephemeral && !employee && !investigation,
            launched: false,
            pending: None,
        }));

        let mcp = Arc::new(Mutex::new(McpAvailability::default()));
        let writer_mcp = mcp.clone();
        let writer_thread_id = thread_id.clone();
        let writer_paginated_history = paginated_history.clone();
        let writer_turn_id = turn_id.clone();
        let writer_turn_ids = turn_ids.clone();
        let writer_pending_rollbacks = pending_rollbacks.clone();
        let writer_pending_steers = pending_steers.clone();
        let writer_pending_removals = pending_removals.clone();
        let writer_background_rpcs = background_rpcs.clone();
        let writer_goal_rpcs = goal_rpcs.clone();
        let writer_title_generation = title_generation.clone();
        let writer_events = events.clone();
        let writer_shutdown = process_shutdown.clone();
        let cwd_string = cwd.display().to_string();
        let (config_checked, config_ready) = bounded(1);
        thread::Builder::new()
            .name("waku-codex-writer".into())
            .spawn(move || {
                let mut stdin = stdin;
                let initialize = json!({
                    "method": "initialize",
                    "id": 0,
                    "params": {
                        "clientInfo": {
                            "name": "waku",
                            "title": "Goddard",
                            "version": env!("CARGO_PKG_VERSION")
                        },
                        "capabilities": {
                            "experimentalApi": true
                        }
                    }
                });
                if write_json_line(&mut stdin, &initialize).is_err()
                    || write_json_line(
                        &mut stdin,
                        &json!({
                            "method": "initialized",
                            "params": {}
                        }),
                    )
                    .is_err()
                {
                    let _ = writer_events.send(DriverEvent::localized_error(localized!(
                        "errors.initialize_codex_app_server"
                    )));
                    return;
                }

                if investigation
                    && (write_json_line(&mut stdin, &json!({
                        "method": "config/read", "id": 2, "params": {"cwd": cwd_string}
                    })).is_err()
                        || config_ready.recv_timeout(Duration::from_secs(15)) != Ok(true))
                {
                    return;
                }

                if let Some(computer_use_skill_root) = computer_use_skill_root {
                    // Register Goddard's bundled skill through Codex's discoverable-skill
                    // mechanism. Keep the skill out of developerInstructions so it is
                    // loaded and displayed like Codex's own bundled skills.
                    if write_json_line(
                        &mut stdin,
                        &json!({
                            "method": "skills/extraRoots/set",
                            "id": "goddard-computer-use-skill",
                            "params": {
                                "extraRoots": [computer_use_skill_root.display().to_string()]
                            }
                        }),
                    )
                    .is_err()
                    {
                        let _ = writer_events.send(DriverEvent::localized_error(localized!(
                            "errors.register_computer_use_skill"
                        )));
                        return;
                    }
                }

                // Every turn carries its own model, effort and tier, so changing
                // one of those is a new value here rather than a new process.
                // The permission policy is deliberately not in that set — see
                // `apply_options`.
                let (approval_policy, sandbox, approvals_reviewer) = if read_only {
                    // Auto chooses the reviewer. Never allow a sandbox escape.
                    ("never","read-only","auto_review")
                } else { codex_permissions(mode) };
                let mut model = model;
                let mut reasoning_effort = reasoning_effort;
                let mut service_tier = service_tier;
                // Codex cannot register agent definitions, so delegation is
                // hint-only: the session learns `spawn_agent` exists through
                // `developerInstructions`, which a resumed thread keeps from
                // its original start. The agent-surface note rides the same
                // field.
                let mut developer_instructions: Vec<String> =
                    agent_instruction.iter().cloned().collect();
                if let Some(hint) = &computer_use_hint {
                    developer_instructions.push(hint.clone());
                }
                if subagents
                    .as_ref()
                    .is_some_and(|spec| !spec.agents.is_empty())
                {
                    if let Some(hint) = subagents.as_ref().and_then(crate::subagents::codex_hint) {
                        developer_instructions.push(hint);
                    }
                }
                let mut open_thread = if let Some(thread_id) = provider_session_id {
                    let mut params = json!({
                        "threadId": thread_id,
                        "cwd": cwd_string,
                        "approvalPolicy": approval_policy,
                        "sandbox": sandbox,
                        "approvalsReviewer": approvals_reviewer
                    });
                    if let Some(model) = model.as_deref() {
                        params["model"] = json!(model);
                    }
                    if let Some(service_tier) = service_tier.as_deref() {
                        params["serviceTier"] = json!(service_tier);
                    }
                    json!({
                        "method": "thread/resume",
                        "id": 1,
                        "params": params
                    })
                } else {
                    let mut params = json!({
                        "cwd": cwd_string,
                        "approvalPolicy": approval_policy,
                        "sandbox": sandbox,
                        "approvalsReviewer": approvals_reviewer,
                        "serviceName": "waku"
                    });
                    if !developer_instructions.is_empty() {
                        params["developerInstructions"] =
                            json!(developer_instructions.join("\n\n"));
                    }
                    if ephemeral {
                        // Never persisted or synced — a distilled thread must
                        // not surface as a task in the ChatGPT app.
                        params["ephemeral"] = json!(true);
                    }
                    if let Some(model) = model.as_deref() {
                        params["model"] = json!(model);
                    }
                    if let Some(service_tier) = service_tier.as_deref() {
                        params["serviceTier"] = json!(service_tier);
                    }
                    json!({
                        "method": "thread/start",
                        "id": 1,
                        "params": params
                    })
                };
                if employee && let Some(effort) = reasoning_effort.as_deref() {
                    open_thread["params"]["config"] = json!({"model_reasoning_effort": effort});
                }
                let _ = write_json_line(&mut stdin, &open_thread);

                let mut next_request_id = 10_u64;
                let mut sketch_listening = false;
                while let Ok(command) = command_rx.recv() {
                    let message = match command {
                        CommandMessage::Prompt(text) => {
                            let Some(thread_id) = wait_for_thread_id(&writer_thread_id) else {
                                let _ = writer_events.send(DriverEvent::localized_error(
                                    localized!("errors.codex_thread_open_incomplete"),
                                ));
                                continue;
                            };
                            {
                                let mut title = writer_title_generation.lock();
                                if title.enabled && !title.launched && title.pending.is_none() {
                                    // The prompt text carries the daemon's
                                    // injected context blocks; the title
                                    // turn summarizes only what the user typed.
                                    title.pending = Some(CodexTitleRequest {
                                        prompt: waku_protocol::model::strip_injected_prompt_blocks(
                                            &text,
                                        ),
                                    });
                                }
                            }
                            next_request_id += 1;
                            // Codex applies a pending MCP reload at the next turn boundary.
                            if !investigation && writer_mcp.lock().should_reload(&text) {
                                let _ = write_json_line(
                                    &mut stdin,
                                    &json!({
                                        "id": format!("mcp-auto-{next_request_id}"), "method": "config/mcpServer/reload"
                                    }),
                                );
                                next_request_id += 1;
                            }
                            let mut params = turn_start_params(
                                &thread_id,
                                text,
                                approval_policy,
                                approvals_reviewer,
                                sandbox,
                            );
                            if let Some(model) = model.as_deref() {
                                params["model"] = json!(model);
                            }
                            if let Some(reasoning_effort) = reasoning_effort.as_deref() {
                                params["effort"] = json!(reasoning_effort);
                            }
                            if let Some(service_tier) = service_tier.as_deref() {
                                params["serviceTier"] = json!(service_tier);
                            }
                            json!({
                                "method": "turn/start",
                                "id": next_request_id,
                                "params": params
                            })
                        }
                        CommandMessage::Steer(text) => {
                            let (thread_id, active_turn_id) = (
                                writer_thread_id.lock().clone(),
                                writer_turn_id.lock().clone(),
                            );
                            let (Some(thread_id), Some(expected_turn_id)) =
                                (thread_id, active_turn_id)
                            else {
                                let _ = writer_events.send(DriverEvent::steer_rejected_keyed(
                                    text,
                                    localized!(
                                        "errors.provider_no_active_turn",
                                        provider = "Codex"
                                    ),
                                ));
                                continue;
                            };
                            next_request_id += 1;
                            let request_id = next_request_id;
                            writer_pending_steers
                                .lock()
                                .insert(request_id, text.clone());
                            let message = json!({
                                "method": "turn/steer",
                                "id": request_id,
                                "params": {
                                    "threadId": thread_id,
                                    "expectedTurnId": expected_turn_id,
                                    "input": [{"type": "text", "text": text}]
                                }
                            });
                            if let Err(error) = write_json_line(&mut stdin, &message)
                                && let Some(text) = writer_pending_steers.lock().remove(&request_id)
                            {
                                let _ = writer_events.send(DriverEvent::steer_rejected_keyed(
                                    text,
                                    localized!(
                                        "errors.provider_transport_write",
                                        provider = "Codex",
                                        error = error
                                    ),
                                ));
                            }
                            continue;
                        }
                        CommandMessage::Compact => {
                            // The response is `{}` on admit; progress arrives
                            // as turn/item notifications with a
                            // `contextCompaction` item. A request error
                            // surfaces through the unmatched-response error
                            // path in `handle_codex_message`.
                            let Some(thread_id) = wait_for_thread_id(&writer_thread_id) else {
                                let _ = writer_events.send(DriverEvent::localized_error(
                                    localized!("errors.codex_thread_open_incomplete"),
                                ));
                                continue;
                            };
                            next_request_id += 1;
                            json!({
                                "method": "thread/compact/start",
                                "id": next_request_id,
                                "params": {"threadId": thread_id}
                            })
                        }
                        CommandMessage::Cancel => {
                            let (Some(thread_id), Some(turn_id)) = (
                                writer_thread_id.lock().clone(),
                                writer_turn_id.lock().clone(),
                            ) else {
                                continue;
                            };
                            next_request_id += 1;
                            json!({
                                "method": "turn/interrupt",
                                "id": next_request_id,
                                "params": {"threadId": thread_id, "turnId": turn_id}
                            })
                        }
                        CommandMessage::Respond {
                            request_id,
                            option_id,
                        } => {
                            let id = parse_rpc_id(&request_id);
                            json!({
                                "id": id,
                                "result": {"decision": if investigation { "decline" } else { option_id.as_str() }}
                            })
                        }
                        CommandMessage::RespondUserInput {
                            request_id,
                            answers,
                        } => {
                            let answers = answers
                                .into_iter()
                                .map(|answer| {
                                    (answer.question_id, json!({"answers": answer.answers}))
                                })
                                .collect::<serde_json::Map<_, _>>();
                            json!({
                                "id": parse_rpc_id(&request_id),
                                "result": {"answers": answers}
                            })
                        }
                        CommandMessage::Rollback { turns, response } => {
                            let Some(thread_id) = wait_for_thread_id(&writer_thread_id) else {
                                let _ =
                                    response.send(Err(tr!("errors.codex_thread_open_incomplete")));
                                continue;
                            };
                            next_request_id += 1;
                            let request_id = next_request_id;
                            let paginated = *writer_paginated_history.lock();
                            let (pending, message) = if paginated {
                                (
                                    PendingRollback::Page {
                                        thread_id: thread_id.clone(),
                                        remaining: turns,
                                        total_turns: turns,
                                        response,
                                    },
                                    json!({
                                        "method": "thread/turns/list",
                                        "id": request_id,
                                        "params": {
                                            "threadId": thread_id,
                                            "sortDirection": "desc",
                                            "itemsView": "notLoaded",
                                            "limit": turns.min(100)
                                        }
                                    }),
                                )
                            } else {
                                (
                                    PendingRollback::Legacy { turns, response },
                                    json!({
                                        "method": "thread/rollback",
                                        "id": request_id,
                                        "params": {"threadId": thread_id, "numTurns": turns}
                                    }),
                                )
                            };
                            writer_pending_rollbacks.lock().insert(request_id, pending);
                            if let Err(error) = write_json_line(&mut stdin, &message)
                                && let Some(pending) =
                                    writer_pending_rollbacks.lock().remove(&request_id)
                            {
                                let _ = pending
                                    .rollback_response()
                                    .send(Err(format!("Codex transport write failed: {error}")));
                            }
                            continue;
                        }
                        CommandMessage::RollbackPage {
                            thread_id,
                            cursor,
                            remaining,
                            total_turns,
                            response,
                        } => {
                            next_request_id += 1;
                            let request_id = next_request_id;
                            writer_pending_rollbacks.lock().insert(
                                request_id,
                                PendingRollback::Page {
                                    thread_id: thread_id.clone(),
                                    remaining,
                                    total_turns,
                                    response,
                                },
                            );
                            let message = json!({
                                "method": "thread/turns/list",
                                "id": request_id,
                                "params": {
                                    "threadId": thread_id,
                                    "cursor": cursor,
                                    "sortDirection": "desc",
                                    "itemsView": "notLoaded",
                                    "limit": remaining.min(100)
                                }
                            });
                            if let Err(error) = write_json_line(&mut stdin, &message)
                                && let Some(pending) =
                                    writer_pending_rollbacks.lock().remove(&request_id)
                            {
                                let _ = pending
                                    .rollback_response()
                                    .send(Err(format!("Codex transport write failed: {error}")));
                            }
                            continue;
                        }
                        CommandMessage::RollbackRevert {
                            thread_id,
                            before_turn_id,
                            turns,
                            response,
                        } => {
                            next_request_id += 1;
                            let request_id = next_request_id;
                            writer_pending_rollbacks
                                .lock()
                                .insert(request_id, PendingRollback::Revert { turns, response });
                            let message = json!({
                                "method": "thread/revert",
                                "id": request_id,
                                "params": {
                                    "threadId": thread_id,
                                    "beforeTurnId": before_turn_id
                                }
                            });
                            if let Err(error) = write_json_line(&mut stdin, &message)
                                && let Some(pending) =
                                    writer_pending_rollbacks.lock().remove(&request_id)
                            {
                                let _ = pending
                                    .rollback_response()
                                    .send(Err(format!("Codex transport write failed: {error}")));
                            }
                            continue;
                        }
                        CommandMessage::PrepareFork {
                            turns_to_remove,
                            response,
                        } => {
                            let Some(thread_id) = wait_for_thread_id(&writer_thread_id) else {
                                let _ =
                                    response.send(Err(tr!("errors.codex_thread_open_incomplete")));
                                continue;
                            };
                            let last_turn_id = {
                                let turn_ids = writer_turn_ids.lock();
                                match fork_last_turn_id(&turn_ids, turns_to_remove) {
                                    Ok(turn_id) => turn_id,
                                    Err(error) => {
                                        let _ = response.send(Err(error));
                                        continue;
                                    }
                                }
                            };
                            let _ = response.send(Ok((thread_id, last_turn_id)));
                            continue;
                        }
                        CommandMessage::Options(options) => {
                            model = options.model;
                            reasoning_effort = options.reasoning_effort;
                            service_tier = options.service_tier;
                            continue;
                        }
                        CommandMessage::Goal(operation) => {
                            let quiet = matches!(operation, GoalOperation::Refresh);
                            if writer_goal_rpcs.lock().unsupported {
                                if !quiet {
                                    let _ = writer_events.send(DriverEvent::localized_error(
                                        localized!("errors.codex_goals_unsupported"),
                                    ));
                                }
                                continue;
                            }
                            let Some(thread_id) = wait_for_thread_id(&writer_thread_id) else {
                                if !quiet {
                                    let _ = writer_events.send(DriverEvent::localized_error(
                                        localized!("errors.codex_thread_open_incomplete"),
                                    ));
                                }
                                continue;
                            };
                            next_request_id += 1;
                            let request_id = next_request_id;
                            let (pending, message) = match operation {
                                GoalOperation::Refresh => (
                                    PendingGoalRpc::Get { quiet: true },
                                    json!({
                                        "method": "thread/goal/get",
                                        "id": request_id,
                                        "params": {"threadId": thread_id}
                                    }),
                                ),
                                GoalOperation::Clear => (
                                    PendingGoalRpc::Clear,
                                    json!({
                                        "method": "thread/goal/clear",
                                        "id": request_id,
                                        "params": {"threadId": thread_id}
                                    }),
                                ),
                                GoalOperation::Set {
                                    objective,
                                    status,
                                    replace: true,
                                } => (
                                    PendingGoalRpc::ClearThenSet { objective, status },
                                    json!({
                                        "method": "thread/goal/clear",
                                        "id": request_id,
                                        "params": {"threadId": thread_id}
                                    }),
                                ),
                                GoalOperation::Set {
                                    objective,
                                    status,
                                    replace: false,
                                } => (
                                    PendingGoalRpc::Set,
                                    json!({
                                        "method": "thread/goal/set",
                                        "id": request_id,
                                        "params": goal_set_params(&thread_id, objective, status)
                                    }),
                                ),
                            };
                            writer_goal_rpcs.lock().pending.insert(request_id, pending);
                            message
                        }
                        CommandMessage::ReloadMcpServers => {
                            next_request_id += 1;
                            json!({"method":"config/mcpServer/reload","id":format!("mcp-reload-{next_request_id}")})
                        }
                        CommandMessage::RefreshBackgroundWork => {
                            // Reuse the active session's background poll. Only probe the
                            // known loopback endpoint, never an address from an error.
                            let check_sketch = writer_mcp.lock().failures.get("sketch")
                                .is_some_and(|detail| detail.contains("http://localhost:31126/mcp"));
                            let listening = check_sketch && std::net::TcpStream::connect_timeout(
                                &std::net::SocketAddr::from(([127, 0, 0, 1], 31126)),
                                Duration::from_millis(50),
                            ).is_ok();
                            if listening && !sketch_listening {
                                next_request_id += 1;
                                let _ = write_json_line(&mut stdin, &json!({
                                    "id": format!("mcp-auto-{next_request_id}"), "method": "config/mcpServer/reload"
                                }));
                            }
                            sketch_listening = listening;
                            if writer_background_rpcs.lock().unsupported {
                                continue;
                            }
                            let Some(thread_id) = wait_for_thread_id(&writer_thread_id) else {
                                continue;
                            };
                            next_request_id += 1;
                            writer_background_rpcs.lock().lists.insert(next_request_id);
                            json!({
                                "method": "thread/backgroundTerminals/list",
                                "id": next_request_id,
                                "params": {
                                    "threadId": thread_id,
                                    "cursor": null,
                                    "limit": 100
                                }
                            })
                        }
                        CommandMessage::StopBackgroundWork { key, control_id } => {
                            let Some(thread_id) = wait_for_thread_id(&writer_thread_id) else {
                                let _ = writer_events.send(DriverEvent::BackgroundWork(
                                    BackgroundWorkEvent::StopFailed {
                                        key,
                                        message: tr!("errors.codex_thread_open_incomplete"),
                                        message_i18n: Some(
                                            localized!("errors.codex_thread_open_incomplete").1,
                                        ),
                                    },
                                ));
                                continue;
                            };
                            next_request_id += 1;
                            writer_background_rpcs
                                .lock()
                                .stops
                                .insert(next_request_id, key);
                            json!({
                                "method": "thread/backgroundTerminals/terminate",
                                "id": next_request_id,
                                "params": {
                                    "threadId": thread_id,
                                    "processId": control_id
                                }
                            })
                        }
                        CommandMessage::GeneratedTitle(title) => {
                            let Some(thread_id) = wait_for_thread_id(&writer_thread_id) else {
                                continue;
                            };
                            // Update Goddard even if persisting the name back to
                            // Codex fails; the app-server notification will
                            // echo the same value when the write succeeds.
                            let _ = writer_events
                                .send(DriverEvent::AutoTitleUpdated(Some(title.clone())));
                            next_request_id += 1;
                            json!({
                                "method": "thread/name/set",
                                "id": next_request_id,
                                "params": {"threadId": thread_id, "name": title}
                            })
                        }
                        CommandMessage::DeleteThread { done } => {
                            let Some(thread_id) = wait_for_thread_id(&writer_thread_id) else {
                                let _ = done.send(());
                                continue;
                            };
                            next_request_id += 1;
                            writer_pending_removals.lock().insert(
                                next_request_id,
                                PendingThreadRemoval {
                                    done,
                                    retried: false,
                                },
                            );
                            json!({
                                "method": "thread/delete",
                                "id": next_request_id,
                                "params": {"threadId": thread_id}
                            })
                        }
                        CommandMessage::ArchiveThread { done } => {
                            let Some(thread_id) = wait_for_thread_id(&writer_thread_id) else {
                                let _ = done.send(());
                                continue;
                            };
                            next_request_id += 1;
                            writer_pending_removals.lock().insert(
                                next_request_id,
                                PendingThreadRemoval {
                                    done,
                                    retried: true,
                                },
                            );
                            json!({
                                "method": "thread/archive",
                                "id": next_request_id,
                                "params": {"threadId": thread_id}
                            })
                        }
                        CommandMessage::Shutdown => break,
                    };
                    if matches!(message["method"].as_str(), Some("turn/start" | "turn/steer"))
                        && still_authorized.as_ref().is_some_and(|check| !check()) {
                        let _ = writer_shutdown.try_send(());
                        let _ = writer_events.send(DriverEvent::Error("Employee access or workspace changed. Work stopped. Retry admission.".into()));
                        break;
                    }
                    if let Err(error) = write_json_line(&mut stdin, &message) {
                        let _ = writer_events.send(DriverEvent::localized_error(localized!(
                            "errors.provider_transport_write",
                            provider = "Codex",
                            error = error
                        )));
                        break;
                    }
                }
            })?;

        let reader_thread_id = thread_id.clone();
        let reader_paginated_history = paginated_history;
        let reader_turn_id = turn_id.clone();
        let reader_turn_ids = turn_ids.clone();
        let reader_pending_rollbacks = pending_rollbacks.clone();
        let reader_pending_steers = pending_steers.clone();
        let reader_pending_removals = pending_removals.clone();
        let reader_background_rpcs = background_rpcs.clone();
        let reader_goal_rpcs = goal_rpcs.clone();
        let reader_title_generation = title_generation;
        let reader_commands = commands.clone();
        let reader_events = events.clone();
        let reader_thread_lease = thread_lease.clone();
        let reader_process_shutdown = process_shutdown.clone();
        let reader_thread = thread::Builder::new()
            .name("waku-codex-reader".into())
            .spawn(move || {
                let mut stream_state = CodexStreamState {
                    mcp,
                    ..Default::default()
                };
                for line in BufReader::new(stdout).lines() {
                    match line {
                        Ok(line) if !line.trim().is_empty() => {
                            match serde_json::from_str::<Value>(&line) {
                                Ok(value) => {
                                    if investigation && value["id"] == 2 && value.get("method").is_none() {
                                        let check_config = verify_investigation_config(&value["result"]["config"]);
                                        let safe = check_config.is_ok();
                                        let _ = config_checked.try_send(safe);
                                        if let Err(error) = check_config {
                                            if let Some((tx, ..)) = check.take() {
                                                let _ = tx.send(Err(error));
                                            }
                                            let _ = reader_process_shutdown.try_send(());
                                            break;
                                        }
                                        continue;
                                    }
                                    if value.get("id").and_then(Value::as_u64) == Some(1)
                                        && let Some(mode) = value
                                            .pointer("/result/thread/historyMode")
                                            .and_then(Value::as_str)
                                    {
                                        *reader_paginated_history.lock() = mode == "paginated";
                                    }
                                    if value.get("id").and_then(Value::as_u64) == Some(1)
                                        && let Some(id) = value
                                            .pointer("/result/thread/id")
                                            .and_then(Value::as_str)
                                        && let Err(error) = reader_thread_lease.claim(id)
                                    {
                                        let _ = reader_events
                                            .send(DriverEvent::Error(error.to_string()));
                                        let _ = reader_commands.send(CommandMessage::Shutdown);
                                        let _ = reader_process_shutdown.try_send(());
                                        continue;
                                    }
                                    if value.get("method").is_none()
                                        && value.get("id").and_then(Value::as_u64) == Some(1)
                                        && let Some((tx, cwd, model, effort)) = check.take()
                                    {
                                        let result = if investigation {
                                            verify_investigation_thread(&value["result"], &cwd).map(|()| String::new())
                                        } else {
                                            verify_employee_thread(&value["result"], &cwd, model.as_deref(), effort.as_deref(), read_only)
                                        };
                                        let failed = result.is_err();
                                        if tx.send(result).is_err() || failed {
                                            let _ = reader_process_shutdown.try_send(());
                                            break;
                                        }
                                    }
                                    if employee && value["method"] == "model/rerouted" {
                                        let _ = reader_process_shutdown.try_send(());
                                        let _ = reader_events.send(DriverEvent::Error("Codex changed the verified employee model. Work stopped. Restore the requested model and retry.".into()));
                                        break;
                                    }
                                    // A thread-removal response settles the
                                    // headless teardown waiter; nothing else
                                    // interprets the frame.
                                    if value.get("method").is_none()
                                        && let Some(id) = value.get("id").and_then(Value::as_u64)
                                        && let Some(pending) =
                                            reader_pending_removals.lock().remove(&id)
                                    {
                                        match (
                                            value.pointer("/error/message").and_then(Value::as_str),
                                            pending.retried,
                                        ) {
                                            // `thread/delete` predates this
                                            // binary — archive hides the
                                            // thread from `thread/list`
                                            // instead.
                                            (Some(_), false) => {
                                                let _ = reader_commands.send(
                                                    CommandMessage::ArchiveThread {
                                                        done: pending.done,
                                                    },
                                                );
                                            }
                                            (Some(error), true) => {
                                                eprintln!("Codex thread removal failed: {error}");
                                                let _ = pending.done.send(());
                                            }
                                            (None, _) => {
                                                let _ = pending.done.send(());
                                            }
                                        }
                                        continue;
                                    }
                                    let main_turn_started = is_codex_turn_started(
                                        &value,
                                        reader_thread_id.lock().as_deref(),
                                    );
                                    handle_codex_message(
                                        value,
                                        &reader_thread_id,
                                        &reader_turn_id,
                                        &reader_turn_ids,
                                        &reader_pending_rollbacks,
                                        &reader_pending_steers,
                                        &reader_background_rpcs,
                                        &reader_goal_rpcs,
                                        &reader_commands,
                                        &reader_events,
                                        &mut stream_state,
                                    );
                                    if main_turn_started {
                                        let request = {
                                            let mut title = reader_title_generation.lock();
                                            if title.enabled && !title.launched {
                                                let request = title.pending.take();
                                                title.launched = request.is_some();
                                                request
                                            } else {
                                                None
                                            }
                                        };
                                        if let Some(request) = request {
                                            let binary = title_binary.clone();
                                            let cwd = title_cwd.clone();
                                            let sandbox = title_sandbox.clone();
                                            let commands = reader_commands.clone();
                                            let _ = thread::Builder::new()
                                                .name("waku-codex-title".into())
                                                .spawn(move || {
                                                    if let Ok(title) = generate_codex_title(
                                                        &binary,
                                                        &cwd,
                                                        &request.prompt,
                                                        sandbox.as_ref(),
                                                    ) {
                                                        let _ = commands.send(
                                                            CommandMessage::GeneratedTitle(title),
                                                        );
                                                    }
                                                });
                                        }
                                    }
                                }
                                Err(error) => {
                                    let _ = reader_events.send(DriverEvent::localized_error(
                                        localized!(
                                            "errors.provider_invalid_json",
                                            provider = "Codex",
                                            error = error
                                        ),
                                    ));
                                }
                            }
                        }
                        Ok(_) => {}
                        Err(error) => {
                            let _ = reader_events.send(DriverEvent::localized_error(localized!(
                                "errors.provider_transport_read",
                                provider = "Codex",
                                error = error
                            )));
                            break;
                        }
                    }
                }
            })?;

        let last_visible_stderr = Arc::new(Mutex::new(None::<String>));
        let stderr_last_error = last_visible_stderr.clone();
        let stderr_events = events.clone();
        let stderr_thread = thread::Builder::new()
            .name("waku-codex-stderr".into())
            .spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    if is_visible_stderr_notice(&line) {
                        let error = clean_stderr(&line);
                        *stderr_last_error.lock() = Some(error.clone());
                        let _ = stderr_events.send(codex_error_event(error));
                    }
                }
            })?;

        let process_thread_lease = thread_lease.clone();
        thread::Builder::new()
            .name("waku-codex-process".into())
            .spawn(move || {
                let mut child = child;
                let mut shutdown_at = None;
                let mut terminate_sent = false;
                let status = loop {
                    match child.try_wait() {
                        Ok(Some(status)) => break Ok(status),
                        Err(error) => break Err(error),
                        Ok(None) => {}
                    }
                    if shutdown_at.is_none() {
                        if process_shutdown_rx
                            .recv_timeout(Duration::from_millis(200))
                            .is_ok()
                        {
                            shutdown_at = Some(Instant::now());
                        }
                    } else {
                        thread::sleep(Duration::from_millis(20));
                    }
                    if !terminate_sent
                        && shutdown_at
                            .is_some_and(|at: Instant| at.elapsed() >= Duration::from_secs(1))
                    {
                        let _ = child.terminate();
                        terminate_sent = true;
                    }
                    if shutdown_at.is_some_and(|at: Instant| at.elapsed() >= Duration::from_secs(3))
                    {
                        let _ = child.kill();
                        break child.wait();
                    }
                };
                let _ = reader_thread.join();
                let _ = stderr_thread.join();
                process_thread_lease.process_exited();
                match status {
                    Ok(status) if !status.success() && last_visible_stderr.lock().is_none() => {
                        let _ = events.send(DriverEvent::localized_error(localized!(
                            "errors.provider_exited",
                            provider = "Codex app-server",
                            status = status
                        )));
                    }
                    Err(error) => {
                        let _ = events.send(DriverEvent::localized_error(localized!(
                            "errors.read_provider_exit_status",
                            provider = "Codex app-server",
                            error = error
                        )));
                    }
                    _ => {}
                }
                let _ = events.send(DriverEvent::ProcessExited);
            })?;

        Ok(Self {
            commands,
            process_shutdown,
            thread_lease,
            employee,
            binary,
            cwd,
            mode,
            computer_use,
            announced_agent_surface,
            ephemeral,
        })
    }
}

const INVESTIGATION_DISABLED_FEATURES: &[&str] = &[
    "multi_agent",
    "multi_agent_v2",
    "plugins",
    "hooks",
    "apps",
    "skill_mcp_dependency_install",
    "memories",
    "code_mode",
    "network_proxy",
];

// Codex merges table overrides, so an empty mcp_servers table does not
// clear inherited servers. Still verify the effective config before thread/start.
fn disable_investigation_servers(
    command: &mut std::process::Command,
    path: &Path,
) -> anyhow::Result<()> {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let config = raw
        .parse::<toml::Table>()
        .map_err(|_| anyhow!("Could not parse Codex configuration for investigation"))?;
    if let Some(servers) = config.get("mcp_servers").and_then(toml::Value::as_table) {
        for name in servers.keys() {
            anyhow::ensure!(
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
                "Cannot safely override a Codex MCP server name for investigation"
            );
            command
                .arg("-c")
                .arg(format!("mcp_servers.{name}.enabled=false"));
        }
    }
    Ok(())
}

fn verify_investigation_config(config: &Value) -> anyhow::Result<()> {
    for feature in INVESTIGATION_DISABLED_FEATURES {
        anyhow::ensure!(
            config["features"][*feature] == false,
            "Codex did not confirm that {feature} is disabled. The investigation prompt was not sent"
        );
    }
    anyhow::ensure!(
        config["web_search"] == "disabled",
        "Codex did not confirm that web search is disabled. The investigation prompt was not sent"
    );
    anyhow::ensure!(
        config["mcp_servers"]
            .as_object()
            .is_some_and(|servers| servers.values().all(|server| server["enabled"] == false)),
        "Codex did not confirm that all MCP servers are disabled. The investigation prompt was not sent"
    );
    Ok(())
}

fn verify_investigation_thread(result: &Value, cwd: &Path) -> anyhow::Result<()> {
    let sandbox = &result["sandbox"];
    anyhow::ensure!(
        result
            .pointer("/thread/id")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty())
            && result["cwd"].as_str().map(Path::new) == Some(cwd)
            && result["approvalPolicy"] == "never"
            && sandbox["type"] == "readOnly"
            && sandbox
                .get("writableRoots")
                .is_none_or(|roots| roots.as_array().is_some_and(Vec::is_empty))
            && sandbox.get("networkAccess").is_none_or(|v| v == false),
        "Codex did not confirm a read-only sandbox with approvals disabled. The investigation prompt was not sent"
    );
    Ok(())
}

fn verify_employee_thread(
    result: &Value,
    cwd: &Path,
    model: Option<&str>,
    effort: Option<&str>,
    read_only: bool,
) -> anyhow::Result<String> {
    let sandbox = &result["sandbox"];
    let actual_effort = result["reasoningEffort"].as_str();
    anyhow::ensure!(
        result
            .pointer("/thread/id")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty())
            && result["approvalsReviewer"] == "auto_review"
            && result["approvalPolicy"] == if read_only { "never" } else { "on-request" }
            && sandbox["type"]
                == if read_only {
                    "readOnly"
                } else {
                    "workspaceWrite"
                }
            && sandbox
                .get("writableRoots")
                .is_none_or(|roots| roots.as_array().is_some_and(Vec::is_empty))
            && (!read_only || sandbox.get("networkAccess").is_none_or(|v| v == false)),
        "Cannot verify Auto and employee sandbox limits. Connect a compatible Codex runtime. No employee prompt sent"
    );
    anyhow::ensure!(
        result["cwd"].as_str().map(Path::new) == Some(cwd),
        "Codex opened a different directory. Allocate a managed worktree. No employee prompt sent"
    );
    anyhow::ensure!(
        model.is_some()
            && result["model"].as_str() == model
            && actual_effort.is_some_and(|value| !value.is_empty())
            && effort.is_none_or(|requested| Some(requested) == actual_effort),
        "Codex did not confirm the requested model and effort. Select a supported configuration. No employee prompt sent"
    );
    Ok(actual_effort.context("Missing Codex effort")?.to_owned())
}

fn codex_permissions(mode: RuntimeMode) -> (&'static str, &'static str, &'static str) {
    match mode {
        RuntimeMode::Ask => ("untrusted", "read-only", "user"),
        RuntimeMode::AutoAcceptEdits => ("on-request", "workspace-write", "user"),
        RuntimeMode::Auto => ("on-request", "workspace-write", "auto_review"),
        RuntimeMode::FullAccess => ("never", "danger-full-access", "user"),
    }
}

fn codex_sandbox_policy(sandbox: &str) -> Value {
    match sandbox {
        "read-only" => json!({"type": "readOnly"}),
        "danger-full-access" => json!({"type": "dangerFullAccess"}),
        _ => json!({"type": "workspaceWrite"}),
    }
}

fn turn_start_params(
    thread_id: &str,
    text: String,
    approval_policy: &str,
    approvals_reviewer: &str,
    sandbox: &str,
) -> Value {
    json!({
        "threadId": thread_id,
        "input": [{"type": "text", "text": text}],
        "approvalPolicy": approval_policy,
        "approvalsReviewer": approvals_reviewer,
        "sandboxPolicy": codex_sandbox_policy(sandbox),
        // Some current models default reasoning summaries to `none`. Goddard has
        // a native reasoning disclosure, so explicitly request readable text.
        "summary": "auto"
    })
}

/// `thread/goal/set` params. Omitted fields keep their provider-side value,
/// so a status-only change must not resend the objective.
fn goal_set_params(
    thread_id: &str,
    objective: Option<String>,
    status: Option<ThreadGoalStatus>,
) -> Value {
    let mut params = json!({"threadId": thread_id});
    if let Some(objective) = objective {
        params["objective"] = json!(objective);
    }
    if let Some(status) = status
        && let Ok(status) = serde_json::to_value(status)
    {
        params["status"] = status;
    }
    params
}

/// Parse the app-server's `goal` object. [`ThreadGoal`] mirrors its camelCase
/// field names, and serde ignores the extras (`threadId`, timestamps).
fn parse_thread_goal(goal: &Value) -> Option<ThreadGoal> {
    serde_json::from_value(goal.clone()).ok()
}

fn handle_goal_response(
    pending: PendingGoalRpc,
    value: &Value,
    goal_rpcs: &Mutex<GoalRpcState>,
    commands: &Sender<CommandMessage>,
    events: &impl DriverEventSink,
) {
    if let Some(error) = value.pointer("/error/message").and_then(Value::as_str) {
        match pending {
            PendingGoalRpc::Get { quiet } => {
                // The automatic probe classifies support; an older app-server
                // without the goal API should not toast on every connect.
                let lowered = error.to_ascii_lowercase();
                if lowered.contains("method not found") || lowered.contains("unsupported") {
                    goal_rpcs.lock().unsupported = true;
                }
                if !quiet {
                    let _ = events.send(codex_error_event(error.to_owned()));
                }
            }
            PendingGoalRpc::Set | PendingGoalRpc::Clear | PendingGoalRpc::ClearThenSet { .. } => {
                let _ = events.send(codex_error_event(error.to_owned()));
            }
        }
        return;
    }
    match pending {
        PendingGoalRpc::Get { .. } => {
            let goal = value.pointer("/result/goal").and_then(parse_thread_goal);
            let _ = events.send(DriverEvent::GoalUpdated(goal));
        }
        PendingGoalRpc::Set => {
            if let Some(goal) = value.pointer("/result/goal").and_then(parse_thread_goal) {
                let _ = events.send(DriverEvent::GoalUpdated(Some(goal)));
            }
        }
        PendingGoalRpc::Clear => {
            let _ = events.send(DriverEvent::GoalUpdated(None));
        }
        PendingGoalRpc::ClearThenSet { objective, status } => {
            let _ = events.send(DriverEvent::GoalUpdated(None));
            let _ = commands.send(CommandMessage::Goal(GoalOperation::Set {
                objective,
                status,
                replace: false,
            }));
        }
    }
}

impl DriverControl for CodexDriver {
    fn begin_shutdown(&self) {
        if let Some(runtime) = &self.computer_use {
            runtime.begin_shutdown();
        }
        self.thread_lease.close();
        let _ = self.commands.send(CommandMessage::Shutdown);
        let _ = self.process_shutdown.try_send(());
    }

    fn prompt(&self, prompt: String) {
        let _ = self.commands.send(CommandMessage::Prompt(prompt));
    }

    fn supports_steer(&self) -> bool {
        true
    }

    fn agent_surface_delivery(&self) -> AgentSurfaceDelivery {
        if self.announced_agent_surface {
            AgentSurfaceDelivery::Announced
        } else {
            AgentSurfaceDelivery::Silent
        }
    }

    fn steer(&self, prompt: String) {
        let _ = self.commands.send(CommandMessage::Steer(prompt));
    }

    fn cancel(&self) {
        let _ = self.commands.send(CommandMessage::Cancel);
    }

    fn cancel_computer_use(&self) {
        if let Some(runtime) = self.computer_use.as_ref() {
            runtime.stop();
        }
    }

    fn computer_use_available(&self) -> bool {
        self.computer_use.is_some()
    }

    fn reload_mcp_servers(&self) {
        let _ = self.commands.send(CommandMessage::ReloadMcpServers);
    }

    fn refresh_background_work(&self) {
        let _ = self.commands.send(CommandMessage::RefreshBackgroundWork);
    }

    fn stop_background_work(&self, key: BackgroundWorkKey, control_id: String) {
        let _ = self
            .commands
            .send(CommandMessage::StopBackgroundWork { key, control_id });
    }

    fn respond(&self, request_id: String, option_id: String) {
        let _ = self.commands.send(CommandMessage::Respond {
            request_id,
            option_id,
        });
    }

    fn respond_user_input(&self, request_id: String, answers: Vec<UserInputAnswer>) {
        let _ = self.commands.send(CommandMessage::RespondUserInput {
            request_id,
            answers,
        });
    }

    fn goal(&self, operation: GoalOperation) {
        let _ = self.commands.send(CommandMessage::Goal(operation));
    }

    fn compact(&self) {
        let _ = self.commands.send(CommandMessage::Compact);
    }

    fn delete_provider_session(&self) {
        if self.ephemeral {
            // Nothing was persisted, and the app-server rejects removal of
            // an ephemeral thread.
            return;
        }
        let (done, wait) = bounded(1);
        if self
            .commands
            .send(CommandMessage::DeleteThread { done })
            .is_ok()
        {
            // The writer issues the request and the reader acknowledges its
            // response; a dead app-server drops the sender and ends the wait.
            let _ = wait.recv_timeout(Duration::from_secs(10));
        }
    }

    fn apply_options(&self, options: SessionOptions) -> bool {
        // Model, effort and tier ride on every `turn/start`, so the next turn
        // picks them up. The approval policy and sandbox are not treated the
        // same way even though they are also per-turn fields: loosening or
        // tightening what an already-running agent may touch deserves a fresh
        // thread, so a mode change asks to be restarted instead.
        if self.employee || options.mode != self.mode {
            return false;
        }
        self.commands.send(CommandMessage::Options(options)).is_ok()
    }

    fn rollback(&self, turns: usize) -> anyhow::Result<Option<ProviderResumeCursor>> {
        if turns == 0 {
            return Ok(None);
        }
        let (response_tx, response_rx) = bounded(1);
        self.commands
            .send(CommandMessage::Rollback {
                turns,
                response: response_tx,
            })
            .context("Codex driver stopped before rollback")?;
        response_rx
            .recv_timeout(Duration::from_secs(60))
            .context("timed out waiting for Codex conversation rollback")?
            .map_err(anyhow::Error::msg)?;
        Ok(None)
    }

    fn fork(&self, turns_to_remove: usize) -> anyhow::Result<ProviderResumeCursor> {
        let (response_tx, response_rx) = bounded(1);
        self.commands
            .send(CommandMessage::PrepareFork {
                turns_to_remove,
                response: response_tx,
            })
            .context("Codex driver stopped before forking")?;
        let (thread_id, last_turn_id) = response_rx
            .recv_timeout(Duration::from_secs(15))
            .context("timed out waiting for Codex conversation fork")?
            .map_err(anyhow::Error::msg)?;
        // Keep the source transport free while the caller's background task
        // creates and closes the fork in its own short-lived app-server.
        crate::codex_session::fork_session_at_turn(
            &self.binary,
            &self.cwd,
            &thread_id,
            &last_turn_id,
        )
    }
}

impl Drop for CodexDriver {
    fn drop(&mut self) {
        self.begin_shutdown();
        self.cancel_computer_use();
    }
}

fn write_json_line(writer: &mut impl Write, value: &Value) -> std::io::Result<()> {
    serde_json::to_writer(&mut *writer, value)?;
    writer.write_all(b"\n")?;
    writer.flush()
}

const CODEX_TITLE_INSTRUCTIONS: &str = "Generate a concise title for the user's coding task. Return only a plain title of at most six words. Do not use tools, quotes, markdown, labels, or ending punctuation.";
const CODEX_TITLE_MODEL: &str = "gpt-5.6-luna";
const CODEX_TITLE_TIMEOUT: Duration = Duration::from_secs(60);

fn is_codex_turn_started(value: &Value, thread_id: Option<&str>) -> bool {
    let Some(thread_id) = thread_id else {
        return false;
    };
    value.get("method").and_then(Value::as_str) == Some("turn/started")
        && value.pointer("/params/threadId").and_then(Value::as_str) == Some(thread_id)
}

fn codex_notification_matches_active_thread(
    method: &str,
    params: &Value,
    thread_id: &Mutex<Option<String>>,
    turn_id: &Mutex<Option<String>>,
) -> bool {
    let thread_scoped =
        method.starts_with("thread/") || method.starts_with("turn/") || method.starts_with("item/");
    if !thread_scoped {
        return true;
    }

    let Some(notification_thread_id) = params.get("threadId").and_then(Value::as_str) else {
        // Thread-level updates have historically been accepted without an ID.
        // Turn and item events need one so child events cannot leak through.
        return method.starts_with("thread/");
    };
    if thread_id.lock().as_deref() != Some(notification_thread_id) {
        return false;
    }

    if method == "turn/started" {
        return true;
    }
    if method == "turn/completed" {
        return params
            .pointer("/turn/id")
            .and_then(Value::as_str)
            .is_some_and(|notification_turn_id| {
                turn_id.lock().as_deref() == Some(notification_turn_id)
            });
    }
    if method.starts_with("item/")
        && let Some(notification_turn_id) = params.get("turnId").and_then(Value::as_str)
    {
        return turn_id.lock().as_deref() == Some(notification_turn_id);
    }
    true
}

fn codex_title_thread_params(cwd: &Path) -> Value {
    json!({
        "cwd": cwd.display().to_string(),
        "approvalPolicy": "never",
        "approvalsReviewer": "user",
        "sandbox": "read-only",
        "model": CODEX_TITLE_MODEL,
        "serviceName": "waku-title",
        "baseInstructions": CODEX_TITLE_INSTRUCTIONS,
        "developerInstructions": CODEX_TITLE_INSTRUCTIONS,
        "ephemeral": true
    })
}

fn codex_title_turn_params(thread_id: &str, user_message: &str) -> Value {
    json!({
        "threadId": thread_id,
        "input": [{"type": "text", "text": user_message}],
        "approvalPolicy": "never",
        "approvalsReviewer": "user",
        "sandboxPolicy": {"type": "readOnly"},
        "effort": "low",
        "summary": "none",
        "outputSchema": {
            "type": "object",
            "properties": {
                "title": {"type": "string", "minLength": 1, "maxLength": 80}
            },
            "required": ["title"],
            "additionalProperties": false
        }
    })
}

/// Codex app-server can persist a thread name but does not generate one. Match
/// Codex Desktop's client-owned behavior with an isolated ephemeral turn, then
/// hand the result back to the main writer for `thread/name/set`.
fn generate_codex_title(
    binary: &Path,
    cwd: &Path,
    prompt: &str,
    sandbox: Option<&Arc<crate::sandbox::ShuruVm>>,
) -> anyhow::Result<String> {
    let mut command = crate::command_env::command(binary);
    let command = command
        .args(["app-server", "--listen", "stdio://"])
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = crate::sandbox::spawn(command.command_ref(), sandbox)
        .context("failed to start Codex title generation")?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow!("Codex title generation stdin is unavailable"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("Codex title generation stdout is unavailable"))?;
    let (messages, message_rx) = unbounded::<Value>();
    let reader = thread::Builder::new()
        .name("waku-codex-title-reader".into())
        .spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Ok(value) = serde_json::from_str::<Value>(&line) {
                    let _ = messages.send(value);
                }
            }
        })?;

    let result = (|| -> anyhow::Result<String> {
        write_json_line(
            &mut stdin,
            &json!({
                "method": "initialize",
                "id": 0,
                "params": {
                    "clientInfo": {
                        "name": "waku-title",
                        "title": "Goddard Title",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "capabilities": {"experimentalApi": true}
                }
            }),
        )?;
        write_json_line(&mut stdin, &json!({"method": "initialized", "params": {}}))?;

        write_json_line(
            &mut stdin,
            &json!({
                "method": "thread/start",
                "id": 1,
                "params": codex_title_thread_params(cwd)
            }),
        )?;

        let deadline = Instant::now() + CODEX_TITLE_TIMEOUT;
        let mut title_thread_id = None::<String>;
        let mut generated = None::<String>;
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or_else(|| anyhow!("Codex title generation timed out"))?;
            let value = message_rx
                .recv_timeout(remaining)
                .context("Codex title generation stopped before completion")?;

            if value.get("id").and_then(Value::as_u64) == Some(1) && value.get("method").is_none() {
                if let Some(error) = value.pointer("/error/message").and_then(Value::as_str) {
                    return Err(anyhow!("Codex could not open a title thread: {error}"));
                }
                let thread_id = value
                    .pointer("/result/thread/id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| anyhow!("Codex returned no title thread ID"))?
                    .to_owned();
                title_thread_id = Some(thread_id.clone());
                write_json_line(
                    &mut stdin,
                    &json!({
                        "method": "turn/start",
                        "id": 2,
                        "params": codex_title_turn_params(&thread_id, prompt)
                    }),
                )?;
                continue;
            }

            if value.get("method").and_then(Value::as_str) == Some("item/completed")
                && value.pointer("/params/threadId").and_then(Value::as_str)
                    == title_thread_id.as_deref()
                && value.pointer("/params/item/type").and_then(Value::as_str)
                    == Some("agentMessage")
                && let Some(text) = value.pointer("/params/item/text").and_then(Value::as_str)
            {
                generated = Some(text.to_owned());
                continue;
            }

            if value.get("method").and_then(Value::as_str) == Some("turn/completed")
                && value.pointer("/params/threadId").and_then(Value::as_str)
                    == title_thread_id.as_deref()
            {
                let status = value
                    .pointer("/params/turn/status")
                    .and_then(Value::as_str)
                    .unwrap_or("failed");
                if status != "completed" {
                    let message = value
                        .pointer("/params/turn/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("the title turn did not complete");
                    return Err(anyhow!("Codex title generation failed: {message}"));
                }
                return generated
                    .as_deref()
                    .and_then(normalize_codex_title)
                    .ok_or_else(|| anyhow!("Codex returned an empty task title"));
            }
        }
    })();

    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    let _ = reader.join();
    result
}

fn normalize_codex_title(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let decoded = serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|value| match value {
            Value::String(title) => Some(title),
            Value::Object(object) => object
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_owned),
            _ => None,
        });
    let candidate = decoded.as_deref().unwrap_or(raw);
    let line = candidate
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("```") && *line != "json")?;
    let line = line
        .strip_prefix("Title:")
        .or_else(|| line.strip_prefix("title:"))
        .unwrap_or(line)
        .trim();
    let title = line
        .trim_matches(|character| matches!(character, '"' | '\'' | '`' | '#' | '*' | '_'))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let title = title.trim_end_matches(['.', ',', ':', ';']).trim();
    if title.is_empty() {
        return None;
    }
    let title = title.chars().take(80).collect::<String>();
    let title = title.trim_end().to_owned();
    (!title.is_empty()).then_some(title)
}

fn wait_for_thread_id(thread_id: &Mutex<Option<String>>) -> Option<String> {
    for _ in 0..500 {
        if let Some(thread_id) = thread_id.lock().clone() {
            return Some(thread_id);
        }
        thread::sleep(Duration::from_millis(20));
    }
    None
}

fn fork_last_turn_id(turn_ids: &[String], turns_to_remove: usize) -> Result<String, String> {
    turn_ids
        .len()
        .checked_sub(turns_to_remove + 1)
        .and_then(|index| turn_ids.get(index))
        .cloned()
        .ok_or_else(|| "Codex has no completed turn at that response.".to_owned())
}

const CODEX_CITATION_START: char = '\u{e200}';
const CODEX_CITATION_END: char = '\u{e201}';
const CODEX_CITATION_SEPARATOR: char = '\u{e202}';

#[derive(Default)]
struct McpAvailability {
    failures: HashMap<String, String>,
    requested: Vec<String>,
    shown: Vec<String>,
}

impl McpAvailability {
    fn should_reload(&self, prompt: &str) -> bool {
        if self.failures.is_empty() {
            return false;
        }
        let text = waku_protocol::model::strip_injected_prompt_blocks(prompt);
        self.failures
            .keys()
            .any(|name| mentions_server(&text, name))
    }

    fn show_requested(&mut self, events: &impl DriverEventSink) {
        for (name, detail) in &self.failures {
            if self.shown.contains(name)
                || !self
                    .requested
                    .iter()
                    .any(|text| mentions_server(text, name))
            {
                continue;
            }
            self.shown.push(name.clone());
            mcp_status(events, name, Some(detail));
        }
    }
}

fn mcp_status(events: &impl DriverEventSink, name: &str, error: Option<&str>) {
    let mut item = ActivityItem::new(
        Some(format!("codex-mcp-status:{name}")),
        ActivityKind::Tool,
        if error.is_some() {
            format!("{name} is unavailable")
        } else {
            format!("{name} connected")
        },
        None,
        true,
    );
    item.output = Some(error.unwrap_or_default().to_owned());
    item.failed = error.is_some();
    let _ = events.send(DriverEvent::RichActivity(item));
}

fn mentions_server(text: &str, name: &str) -> bool {
    !name.is_empty()
        && text
            .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
            .any(|word| word.eq_ignore_ascii_case(name))
}

fn mcp_startup_notice(message: &str) -> bool {
    message.contains("MCP startup incomplete")
        || (message.contains("MCP client for `")
            && message.contains("` failed to start: MCP startup failed:"))
}

#[derive(Default)]
struct CodexStreamState {
    mcp: Arc<Mutex<McpAvailability>>,
    citations: HashMap<String, String>,
    citation_numbers: HashMap<String, usize>,
    citation_buffer: String,
    next_citation_number: usize,
    /// Item id and part index of the reasoning chunk currently streaming.
    reasoning_part: Option<(String, u64)>,
}

impl CodexStreamState {
    fn begin_turn(&mut self) {
        self.mcp.lock().requested.clear();
        self.citations.clear();
        self.citation_numbers.clear();
        self.citation_buffer.clear();
        self.next_citation_number = 1;
        self.reasoning_part = None;
    }

    fn capture_citations(&mut self, item: &Value) {
        if item.get("type").and_then(Value::as_str) != Some("webSearch") {
            return;
        }
        let Some(results) = item.get("results").and_then(Value::as_array) else {
            return;
        };
        for result in results {
            let reference = result
                .get("ref_id")
                .or_else(|| result.get("refId"))
                .and_then(Value::as_str)
                .filter(|reference| !reference.is_empty());
            let url = result
                .get("url")
                .and_then(Value::as_str)
                .filter(|url| !url.is_empty());
            if let (Some(reference), Some(url)) = (reference, url) {
                self.citations.insert(reference.into(), url.into());
            }
        }
    }

    fn rewrite_citation_delta(&mut self, delta: &str) -> String {
        self.citation_buffer.push_str(delta);
        let mut input = std::mem::take(&mut self.citation_buffer);
        let mut output = String::with_capacity(input.len());

        loop {
            let Some(start) = input.find(CODEX_CITATION_START) else {
                output.push_str(&input);
                break;
            };
            output.push_str(&input[..start]);
            let marker_start = start + CODEX_CITATION_START.len_utf8();
            let Some(end_offset) = input[marker_start..].find(CODEX_CITATION_END) else {
                self.citation_buffer.push_str(&input[start..]);
                break;
            };
            let marker_end = marker_start + end_offset;
            let marker = &input[marker_start..marker_end];
            let citation = self.render_citation(marker);
            if !citation.is_empty() {
                if output
                    .chars()
                    .last()
                    .is_some_and(|character| !character.is_whitespace())
                {
                    output.push(' ');
                }
                output.push_str(&citation);
            }
            input.drain(..marker_end + CODEX_CITATION_END.len_utf8());
        }

        output
    }

    fn render_citation(&mut self, marker: &str) -> String {
        let mut parts = marker.split(CODEX_CITATION_SEPARATOR);
        if parts.next() != Some("cite") {
            return String::new();
        }

        let mut links = Vec::new();
        for reference in parts.filter(|part| !part.is_empty()) {
            let Some(url) = self.citations.get(reference).cloned() else {
                continue;
            };
            let number = *self
                .citation_numbers
                .entry(reference.into())
                .or_insert_with(|| {
                    let number = self.next_citation_number;
                    self.next_citation_number += 1;
                    number
                });
            links.push(format!("[{number}]({})", markdown_link_destination(&url)));
        }
        links.join(" ")
    }
}

fn markdown_link_destination(url: &str) -> String {
    url.replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)")
}

fn json_id(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(value) => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        _ => None,
    }
}

fn codex_background_terminal(item: &Value) -> Option<BackgroundWorkItem> {
    let item_id = json_id(item.get("itemId").or_else(|| item.get("id")))?;
    let process_id = json_id(item.get("processId"))?;
    let (command, command_i18n) = match item
        .get("command")
        .and_then(Value::as_str)
        .map(str::to_owned)
    {
        Some(command) => (command, None),
        None => {
            let pair = localized!("background.process");
            (pair.0, Some(pair.1))
        }
    };
    let mut work = BackgroundWorkItem::new(
        BackgroundWorkKind::Process,
        item_id,
        command.clone(),
        BackgroundWorkStatus::Running,
    );
    work.title_i18n = command_i18n;
    work.command = Some(command);
    work.cwd = item.get("cwd").and_then(Value::as_str).map(str::to_owned);
    let mut telemetry = Vec::new();
    if let Some(pid) = item.get("osPid").and_then(Value::as_u64) {
        telemetry.push(format!("PID {pid}"));
    }
    if let Some(cpu) = item.get("cpuPercent").and_then(Value::as_f64) {
        telemetry.push(format!("CPU {cpu:.1}%"));
    }
    if let Some(rss_kb) = item.get("rssKb").and_then(Value::as_u64) {
        telemetry.push(format!("{:.1} MB", (rss_kb as f64 / 1024.0).max(0.1)));
    }
    if !telemetry.is_empty() {
        work.detail = Some(telemetry.join("  ·  "));
    }
    work.background = true;
    work.can_stop = true;
    work.control_id = Some(process_id);
    work.updated_at_ms = unix_time_millis();
    Some(work)
}

fn codex_command_work(item: &Value, complete: bool) -> Option<BackgroundWorkItem> {
    if item.get("type").and_then(Value::as_str) != Some("commandExecution") {
        return None;
    }
    let item_id = item.get("id").and_then(Value::as_str)?.to_owned();
    let (command, command_i18n) = match item
        .get("command")
        .and_then(Value::as_str)
        .map(str::to_owned)
    {
        Some(command) => (command, None),
        None => {
            let pair = localized!("background.command");
            (pair.0, Some(pair.1))
        }
    };
    let exit_code = item
        .get("exitCode")
        .and_then(Value::as_i64)
        .and_then(|code| i32::try_from(code).ok());
    let status = if !complete {
        BackgroundWorkStatus::Running
    } else if codex_item_failed(item) || exit_code.is_some_and(|code| code != 0) {
        BackgroundWorkStatus::Failed
    } else {
        BackgroundWorkStatus::Completed
    };
    let mut work = BackgroundWorkItem::new(
        BackgroundWorkKind::Process,
        item_id.clone(),
        command.clone(),
        status,
    );
    work.title_i18n = command_i18n;
    work.command = Some(command);
    work.cwd = item.get("cwd").and_then(Value::as_str).map(str::to_owned);
    work.output = item
        .get("aggregatedOutput")
        .and_then(Value::as_str)
        .filter(|output| !output.is_empty())
        .map(str::to_owned);
    work.duration_ms = item
        .get("durationMs")
        .or_else(|| item.get("duration_ms"))
        .and_then(Value::as_u64);
    work.exit_code = exit_code;
    work.control_id = json_id(item.get("processId"));
    work.origin_activity_id = Some(item_id);
    work.updated_at_ms = unix_time_millis();
    Some(work)
}

fn codex_agent_status(status: &str) -> BackgroundWorkStatus {
    match status {
        "pendingInit" => BackgroundWorkStatus::Starting,
        "running" => BackgroundWorkStatus::Running,
        "completed" | "shutdown" => BackgroundWorkStatus::Completed,
        "interrupted" => BackgroundWorkStatus::Stopped,
        "errored" | "notFound" => BackgroundWorkStatus::Failed,
        _ => BackgroundWorkStatus::Running,
    }
}

fn codex_subagent_work(item: &Value) -> Vec<BackgroundWorkItem> {
    if item.get("type").and_then(Value::as_str) != Some("collabAgentToolCall") {
        return Vec::new();
    }
    let origin = item.get("id").and_then(Value::as_str).map(str::to_owned);
    let (prompt, prompt_i18n) = item
        .get("prompt")
        .and_then(Value::as_str)
        .and_then(|prompt| prompt.lines().find(|line| !line.trim().is_empty()))
        .map(str::trim)
        .filter(|prompt| !prompt.is_empty())
        .map(|prompt| {
            let mut title = prompt.chars().take(96).collect::<String>();
            if prompt.chars().count() > 96 {
                title.push('…');
            }
            title
        })
        .map(|title| (title, None))
        .unwrap_or_else(|| {
            let pair = localized!("background.subagent");
            (pair.0, Some(pair.1))
        });
    let model = item.get("model").and_then(Value::as_str).map(str::to_owned);
    let parent_id = item
        .get("senderThreadId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let role = item
        .get("agentType")
        .or_else(|| item.get("role"))
        .or_else(|| item.get("tool"))
        .and_then(Value::as_str)
        .map(split_camel_case);
    item.get("agentsStates")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(thread_id, state)| {
            let status = codex_agent_status(
                state
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("running"),
            );
            let mut work = BackgroundWorkItem::new(
                BackgroundWorkKind::Subagent,
                thread_id,
                prompt.clone(),
                status,
            );
            work.title_i18n = prompt_i18n.clone();
            work.detail = state
                .get("message")
                .and_then(Value::as_str)
                .filter(|message| !message.is_empty())
                .map(str::to_owned);
            work.background = true;
            work.origin_activity_id = origin.clone();
            work.role = role.clone();
            work.model = model.clone();
            work.parent_id = parent_id.clone();
            work.updated_at_ms = unix_time_millis();
            work
        })
        .collect()
}

fn is_codex_active_writer_error(message: &str) -> bool {
    message
        .to_ascii_lowercase()
        .contains("already has an active writer")
}

fn codex_error_event(message: String) -> DriverEvent {
    if is_codex_active_writer_error(&message) {
        DriverEvent::localized_error(localized!("errors.codex_thread_active_writer"))
    } else {
        DriverEvent::Error(message)
    }
}

#[allow(clippy::too_many_arguments)]
/// Native stream parsing only: the host owns all RPCs and lifecycle events.
#[derive(Default)]
pub(super) struct StableProjection {
    thread: Mutex<Option<String>>,
    turn: Mutex<Option<String>>,
    stream: CodexStreamState,
}
impl StableProjection {
    pub(super) fn set_thread(&mut self, thread: Option<String>) {
        *self.thread.lock() = thread;
    }
    pub(super) fn request(&self, id: &str, value: &Value) -> Option<DriverEvent> {
        let method = value.get("method")?.as_str()?;
        let params = &value["params"];
        if method == "item/tool/requestUserInput" {
            return Some(DriverEvent::UserInputRequested {
                request_id: id.into(),
                questions: codex_user_input_questions(params),
            });
        }
        if method.contains("requestApproval") {
            let (title, detail) = approval_copy(method, params);
            return Some(DriverEvent::Permission {
                request_id: id.into(),
                title,
                detail,
                title_i18n: None,
                detail_i18n: None,
                options: vec![
                    PermissionOption::keyed("accept", localized!("permission.allow_once"), true),
                    PermissionOption::keyed(
                        "acceptForSession",
                        localized!("permission.allow_for_session"),
                        true,
                    ),
                    PermissionOption::keyed("decline", localized!("common.deny"), false),
                ],
            });
        }
        None
    }
    pub(super) fn project(&mut self, value: &Value, events: &impl DriverEventSink) {
        // Requests/responses are resolved through the host's retained native
        // connection; interpreting them here could manufacture a second card.
        if value.get("id").is_some() || value.get("method").is_none() {
            return;
        }
        if value.pointer("/params/threadId").and_then(Value::as_str)
            == self.thread.lock().as_deref()
            && let Some(turn) = value.pointer("/params/turnId").and_then(Value::as_str)
            && self.turn.lock().is_none()
        {
            *self.turn.lock() = Some(turn.into());
        }
        let (commands, _discarded) = unbounded();
        handle_codex_message(
            value.clone(),
            &self.thread,
            &self.turn,
            &Mutex::new(Vec::new()),
            &Mutex::new(HashMap::new()),
            &Mutex::new(HashMap::new()),
            &Mutex::new(BackgroundRpcState::default()),
            &Mutex::new(GoalRpcState::default()),
            &commands,
            events,
            &mut self.stream,
        );
    }
}

fn handle_codex_message(
    value: Value,
    thread_id: &Mutex<Option<String>>,
    turn_id: &Mutex<Option<String>>,
    turn_ids: &Mutex<Vec<String>>,
    pending_rollbacks: &Mutex<HashMap<u64, PendingRollback>>,
    pending_steers: &Mutex<HashMap<u64, String>>,
    background_rpcs: &Mutex<BackgroundRpcState>,
    goal_rpcs: &Mutex<GoalRpcState>,
    commands: &Sender<CommandMessage>,
    events: &impl DriverEventSink,
    stream_state: &mut CodexStreamState,
) {
    // JSON-RPC IDs are scoped to each peer, so an app-server request may use
    // the same numeric ID as one of Goddard's earlier requests. Only messages
    // without a method are responses to Goddard-originated requests.
    let is_response = value.get("method").is_none();
    if is_response && let Some(id) = value["id"].as_str() {
        if id.starts_with("mcp-auto-") {
            return;
        }
        if id.starts_with("mcp-reload-") {
            if let Some(error) = value.pointer("/error/message").and_then(Value::as_str) {
                let mcp = stream_state.mcp.lock();
                for name in &mcp.shown {
                    mcp_status(events, name, Some(error));
                }
            }
            return;
        }
    }
    let pending_goal = is_response
        .then(|| value.get("id").and_then(Value::as_u64))
        .flatten()
        .and_then(|id| goal_rpcs.lock().pending.remove(&id));
    if let Some(pending) = pending_goal {
        handle_goal_response(pending, &value, goal_rpcs, commands, events);
        return;
    }
    let pending_background = is_response
        .then(|| value.get("id").and_then(Value::as_u64))
        .flatten()
        .and_then(|id| background_rpcs.lock().take(id));
    if let Some(pending) = pending_background {
        match pending {
            PendingBackgroundRpc::List => {
                if let Some(error) = value.pointer("/error/message").and_then(Value::as_str) {
                    if error.to_ascii_lowercase().contains("method not found")
                        || error.to_ascii_lowercase().contains("unsupported")
                    {
                        background_rpcs.lock().unsupported = true;
                    }
                } else {
                    let items = value
                        .pointer("/result/data")
                        .or_else(|| value.pointer("/result/items"))
                        .or_else(|| value.get("result"))
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(codex_background_terminal)
                        .collect();
                    let _ = events.send(DriverEvent::BackgroundWork(
                        BackgroundWorkEvent::ReconcileProcesses { items },
                    ));
                }
            }
            PendingBackgroundRpc::Stop(key) => {
                if let Some(error) = value.pointer("/error/message").and_then(Value::as_str) {
                    let _ = events.send(DriverEvent::BackgroundWork(
                        BackgroundWorkEvent::StopFailed {
                            key,
                            message: error.to_owned(),
                            message_i18n: None,
                        },
                    ));
                } else if value.pointer("/result/terminated").and_then(Value::as_bool)
                    == Some(false)
                {
                    let _ = events.send(DriverEvent::BackgroundWork(
                        BackgroundWorkEvent::StopFailed {
                            key,
                            message: tr!("background.stop_not_running"),
                            message_i18n: Some(localized!("background.stop_not_running").1),
                        },
                    ));
                } else {
                    let mut item = BackgroundWorkItem::new(
                        key.kind,
                        key.provider_id.clone(),
                        "",
                        BackgroundWorkStatus::Stopped,
                    );
                    item.key = key;
                    item.background = true;
                    item.updated_at_ms = unix_time_millis();
                    let _ = events.send(DriverEvent::BackgroundWork(BackgroundWorkEvent::Upsert(
                        item,
                    )));
                }
            }
        }
        return;
    }
    if is_response
        && let Some(id) = value.get("id").and_then(Value::as_u64)
        && id != 1
        && let Some(message) = pending_steers.lock().remove(&id)
    {
        if let Some(error) = value.pointer("/error/message").and_then(Value::as_str) {
            let _ = events.send(DriverEvent::SteerRejected {
                submission_id: None,
                message,
                reason: error.to_owned(),
                reason_i18n: None,
                hidden: false,
            });
        } else {
            let _ = events.send(DriverEvent::SteerAccepted {
                submission_id: None,
                message,
                sent_by_task: None,
                hidden: false,
                report_trigger: None,
            });
        }
        return;
    }

    if is_response
        && let Some(id) = value.get("id").and_then(Value::as_u64)
        && id != 1
        && let Some(pending) = pending_rollbacks.lock().remove(&id)
    {
        let error = value
            .pointer("/error/message")
            .and_then(Value::as_str)
            .map(str::to_owned);
        match pending {
            PendingRollback::Page {
                thread_id,
                remaining,
                total_turns,
                response,
            } => {
                if let Some(error) = error {
                    let _ = response.send(Err(error));
                } else if let Some(page) = value.pointer("/result/data").and_then(Value::as_array) {
                    if let Some(turn) = page.get(remaining - 1) {
                        if let Some(before_turn_id) = turn.get("id").and_then(Value::as_str) {
                            let _ = commands.send(CommandMessage::RollbackRevert {
                                thread_id,
                                before_turn_id: before_turn_id.to_owned(),
                                turns: total_turns,
                                response,
                            });
                        } else {
                            let _ =
                                response.send(Err("Codex returned a turn without an ID.".into()));
                        }
                    } else if let Some(cursor) = value
                        .pointer("/result/nextCursor")
                        .and_then(Value::as_str)
                        .filter(|_| !page.is_empty())
                    {
                        let _ = commands.send(CommandMessage::RollbackPage {
                            thread_id,
                            cursor: Some(cursor.to_owned()),
                            remaining: remaining - page.len(),
                            total_turns,
                            response,
                        });
                    } else {
                        let _ = response.send(Err(
                            "Codex has fewer turns than the requested rewind.".into(),
                        ));
                    }
                } else {
                    let _ = response.send(Err("Codex returned an invalid turn page.".into()));
                }
            }
            PendingRollback::Legacy { turns, response }
            | PendingRollback::Revert { turns, response } => {
                let result = error.map_or_else(|| Ok(()), Err);
                if result.is_ok() {
                    let retained = turn_ids.lock().len().saturating_sub(turns);
                    turn_ids.lock().truncate(retained);
                }
                let _ = response.send(result);
            }
        }
        return;
    }

    if is_response && value.get("id").and_then(Value::as_u64) == Some(1) {
        if let Some(id) = value.pointer("/result/thread/id").and_then(Value::as_str) {
            *turn_ids.lock() = value
                .pointer("/result/thread/turns")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|turn| turn.get("id").and_then(Value::as_str).map(str::to_owned))
                .collect();
            *thread_id.lock() = Some(id.to_owned());
            if let Some(title) = value
                .pointer("/result/thread/name")
                .and_then(Value::as_str)
                .filter(|title| !title.trim().is_empty())
            {
                let _ = events.send(DriverEvent::AutoTitleUpdated(Some(title.to_owned())));
            }
            let _ = events.send(DriverEvent::Connected {
                provider_cursor: Some(ProviderResumeCursor::Codex {
                    thread_id: id.to_owned(),
                }),
            });
            // A resumed thread may carry a goal set in an earlier run; probe
            // once so the client shows it without waiting for a notification.
            let _ = commands.send(CommandMessage::Goal(GoalOperation::Refresh));
        } else if let Some(error) = value.pointer("/error/message").and_then(Value::as_str) {
            let _ = events.send(codex_error_event(error.to_owned()));
        }
        return;
    }

    let Some(method) = value.get("method").and_then(Value::as_str) else {
        if let Some(error) = value.pointer("/error/message").and_then(Value::as_str) {
            let _ = events.send(codex_error_event(error.to_owned()));
        }
        return;
    };
    let params = value.get("params").cloned().unwrap_or(Value::Null);
    // One app-server can publish lifecycle notifications for child threads as
    // well as the thread this driver owns. Keep those child turns and their
    // items out of the foreground transcript and don't let their completion
    // settle the parent turn. Server requests carry an id and remain routed
    // through the existing response path so interactive requests can resolve.
    if value.get("id").is_none()
        && !codex_notification_matches_active_thread(method, &params, thread_id, turn_id)
    {
        return;
    }

    match method {
        "turn/started" => {
            stream_state.begin_turn();
            if let Some(id) = params.pointer("/turn/id").and_then(Value::as_str) {
                *turn_id.lock() = Some(id.to_owned());
                let mut turn_ids = turn_ids.lock();
                if turn_ids.last().is_none_or(|last| last != id) {
                    turn_ids.push(id.to_owned());
                }
            }
            let _ = events.send(DriverEvent::TurnStarted);
        }
        "item/agentMessage/delta" => {
            if let Some(delta) = params.get("delta").and_then(Value::as_str) {
                let delta = stream_state.rewrite_citation_delta(delta);
                if !delta.is_empty() {
                    let event = match params
                        .get("itemId")
                        .and_then(Value::as_str)
                        .filter(|id| !id.is_empty())
                    {
                        Some(id) => DriverEvent::TextItem(crate::model::TextItem {
                            id: id.into(),
                            text: delta,
                            complete: false,
                        }),
                        None => DriverEvent::TextDelta(delta),
                    };
                    let _ = events.send(event);
                }
            }
        }
        "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
            if let Some(delta) = params
                .get("delta")
                .and_then(Value::as_str)
                .filter(|delta| !delta.is_empty())
            {
                // Codex splits reasoning into parts and numbers them, but the deltas
                // carry no separator of their own. Concatenating them runs the parts
                // together, which also glues the bold headers into `****`.
                let part = params
                    .get("summaryIndex")
                    .or_else(|| params.get("contentIndex"))
                    .and_then(Value::as_u64)
                    .map(|index| {
                        (
                            params
                                .get("itemId")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                            index,
                        )
                    });
                if let Some(part) = part {
                    let previous = stream_state.reasoning_part.replace(part.clone());
                    if previous.is_some_and(|previous| previous != part) {
                        let _ = events.send(DriverEvent::ReasoningDelta("\n\n".to_owned()));
                    }
                }
                let _ = events.send(DriverEvent::ReasoningDelta(delta.to_owned()));
            }
        }
        "item/commandExecution/outputDelta" => {
            if let (Some(item_id), Some(delta)) = (
                params.get("itemId").and_then(Value::as_str),
                params.get("delta").and_then(Value::as_str),
            ) && !delta.is_empty()
            {
                let _ = events.send(DriverEvent::BackgroundWork(
                    BackgroundWorkEvent::OutputDelta {
                        key: BackgroundWorkKey::new(BackgroundWorkKind::Process, item_id),
                        delta: delta.to_owned(),
                    },
                ));
            }
        }
        "item/started" | "item/completed" => {
            if let Some(item) = params.get("item") {
                if method == "item/started"
                    && item["type"] == "userMessage"
                    && let Some(parts) = item["content"].as_array()
                {
                    let mut mcp = stream_state.mcp.lock();
                    for part in parts {
                        if let Some(text) = part["text"].as_str() {
                            mcp.requested
                                .push(waku_protocol::model::strip_injected_prompt_blocks(text));
                        }
                    }
                    mcp.show_requested(events);
                }
                stream_state.capture_citations(item);
                let complete = method == "item/completed";
                if item.get("type").and_then(Value::as_str) == Some("agentMessage") {
                    if complete
                        && let Some(id) = item
                            .get("id")
                            .and_then(Value::as_str)
                            .filter(|id| !id.is_empty())
                    {
                        stream_state.citation_buffer.clear();
                        let text = stream_state.rewrite_citation_delta(
                            item.get("text").and_then(Value::as_str).unwrap_or_default(),
                        );
                        stream_state.citation_buffer.clear();
                        let _ = events.send(DriverEvent::TextItem(crate::model::TextItem {
                            id: id.into(),
                            text,
                            complete: true,
                        }));
                    }
                    return;
                }
                if item.get("type").and_then(Value::as_str) == Some("contextCompaction") {
                    // `thread/compact/start` reports through the item's
                    // started/completed lifecycle; the id is stable across
                    // both so they update one card.
                    let (title, title_i18n) = if complete {
                        localized!("activity.compacted_context")
                    } else {
                        localized!("activity.compacting_context")
                    };
                    let mut activity = ActivityItem::new(
                        item.get("id").and_then(Value::as_str).map(str::to_owned),
                        ActivityKind::Tool,
                        title,
                        None,
                        complete,
                    );
                    activity.title_i18n = Some(title_i18n);
                    let _ = events.send(DriverEvent::RichActivity(activity));
                    return;
                }
                if let Some(work) = codex_command_work(item, complete) {
                    let _ = events.send(DriverEvent::BackgroundWork(BackgroundWorkEvent::Upsert(
                        work,
                    )));
                }
                for work in codex_subagent_work(item) {
                    let _ = events.send(DriverEvent::BackgroundWork(BackgroundWorkEvent::Upsert(
                        work,
                    )));
                }
                let kind = codex_activity_kind(item);
                if let Some(kind) = kind {
                    let (title, title_i18n) = codex_item_title(item);
                    let output = codex_item_output(item);
                    let image_urls = codex_item_image_urls(item);
                    let detail = codex_item_detail(item, output.as_deref());
                    let mut activity = ActivityItem::new(
                        item.get("id").and_then(Value::as_str).map(str::to_owned),
                        kind,
                        title,
                        detail,
                        complete,
                    )
                    .with_tool_name(
                        if item.get("type").and_then(Value::as_str) == Some("imageGeneration") {
                            Some("image_gen")
                        } else {
                            item.get("tool").and_then(Value::as_str)
                        },
                    )
                    .with_mcp_server(item.get("server").and_then(Value::as_str))
                    .with_arguments(codex_item_arguments(item))
                    .with_activity_source(Some(item))
                    .with_output(output)
                    .with_image_urls(image_urls)
                    .with_failed(codex_item_failed(item));
                    if complete && !activity.failed && activity.source_id.is_some() {
                        activity.sources = codex_search_sources(item);
                    }
                    activity.title_i18n = title_i18n;
                    let _ = events.send(DriverEvent::RichActivity(activity));
                }
            }
        }
        "turn/completed" => {
            stream_state.mcp.lock().requested.clear();
            stream_state.citation_buffer.clear();
            *turn_id.lock() = None;
            let status = params
                .pointer("/turn/status")
                .and_then(Value::as_str)
                .unwrap_or("completed");
            let error = params
                .pointer("/turn/error/message")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let (summary, summary_i18n) =
                if error.as_deref().is_some_and(is_codex_active_writer_error) {
                    let (summary, i18n) = localized!("errors.codex_thread_active_writer");
                    (Some(summary), Some(i18n))
                } else {
                    (error, None)
                };
            let _ = events.send(DriverEvent::TurnFinished {
                success: status == "completed",
                summary,
                summary_i18n,
            });
        }
        "thread/name/updated" => {
            if params.get("threadId").and_then(Value::as_str) == thread_id.lock().as_deref() {
                let title = params
                    .get("threadName")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let _ = events.send(DriverEvent::AutoTitleUpdated(title));
            }
        }
        "thread/tokenUsage/updated" => {
            // `last` is the newest model call, so its total is what occupies
            // the context window right now; `total` sums the whole thread.
            let usage = params.get("tokenUsage");
            let tokens = usage
                .and_then(|usage| usage.pointer("/last/totalTokens"))
                .and_then(Value::as_u64)
                .filter(|tokens| *tokens > 0);
            let window = usage
                .and_then(|usage| usage.get("modelContextWindow"))
                .and_then(Value::as_u64)
                .filter(|window| *window > 0);
            if tokens.is_some() || window.is_some() {
                let _ = events.send(DriverEvent::UsageUpdated {
                    context_tokens: tokens,
                    context_window: window,
                });
            }
        }
        "account/rateLimits/updated" => {
            if let Some(plan) = codex_plan_usage(params.get("rateLimits")) {
                let _ = events.send(DriverEvent::PlanUsageUpdated(plan));
            }
        }
        "thread/goal/updated" => {
            if params.get("threadId").and_then(Value::as_str) == thread_id.lock().as_deref()
                && let Some(goal) = params.get("goal").and_then(parse_thread_goal)
            {
                let _ = events.send(DriverEvent::GoalUpdated(Some(goal)));
            }
        }
        "thread/goal/cleared" => {
            if params.get("threadId").and_then(Value::as_str) == thread_id.lock().as_deref() {
                let _ = events.send(DriverEvent::GoalUpdated(None));
            }
        }
        "error" => {
            // Stream failures nest under `error` with `willRetry` marking a
            // reconnect attempt versus a terminal failure; older app-servers
            // used a flat `message`. A retry sequence is one incident —
            // upsert a single row rather than stacking an error per attempt,
            // and only a final failure becomes an error event.
            let message = params
                .pointer("/error/message")
                .or_else(|| params.get("message"))
                .or_else(|| params.get("error").filter(|error| error.is_string()))
                .and_then(Value::as_str);
            if let Some(message) = message {
                if params.get("willRetry").and_then(Value::as_bool) == Some(true) {
                    let detail = params
                        .pointer("/error/additionalDetails")
                        .and_then(Value::as_str)
                        .filter(|details| !details.is_empty() && *details != message)
                        .map_or_else(
                            || message.to_owned(),
                            |details| format!("{message}: {details}"),
                        );
                    let scope = params
                        .get("turnId")
                        .or_else(|| params.get("threadId"))
                        .and_then(Value::as_str)
                        .unwrap_or("session");
                    let (title, title_i18n) = localized!("activity.provider_retrying");
                    let mut activity = ActivityItem::new(
                        Some(format!("codex-retry:{scope}")),
                        ActivityKind::Tool,
                        title,
                        Some(detail),
                        false,
                    );
                    activity.title_i18n = Some(title_i18n);
                    let _ = events.send(DriverEvent::RichActivity(activity));
                } else {
                    let _ = events.send(codex_error_event(message.to_owned()));
                }
            }
        }
        "warning" => {
            // Transport notices ("Falling back from WebSockets to HTTPS")
            // explain an otherwise silent stall. One row per thread keeps a
            // superseded warning from stacking.
            if let Some(message) = params.get("message").and_then(Value::as_str) {
                if mcp_startup_notice(message) {
                    return;
                }
                let scope = params
                    .get("threadId")
                    .and_then(Value::as_str)
                    .unwrap_or("session");
                let activity = ActivityItem::new(
                    Some(format!("codex-warning:{scope}")),
                    ActivityKind::Tool,
                    message.to_owned(),
                    None,
                    true,
                );
                let _ = events.send(DriverEvent::RichActivity(activity));
            }
        }
        "mcpServer/startupStatus/updated" => {
            if let Some(name) = params["name"].as_str() {
                let mut mcp = stream_state.mcp.lock();
                match params["status"].as_str() {
                    Some("failed") => {
                        if let Some(error) = params["error"].as_str() {
                            let previous = mcp.failures.insert(name.to_owned(), error.to_owned());
                            if mcp.shown.iter().any(|server| server == name) {
                                if previous.as_deref() != Some(error) {
                                    mcp_status(events, name, Some(error));
                                }
                            } else {
                                mcp.show_requested(events);
                            }
                        }
                    }
                    Some("ready") => {
                        mcp.failures.remove(name);
                        if mcp.shown.iter().any(|server| server == name) {
                            mcp.shown.retain(|server| server != name);
                            mcp_status(events, name, None);
                        }
                    }
                    _ => {}
                }
            }
        }
        "item/tool/requestUserInput" if value.get("id").is_some() => {
            let questions = codex_user_input_questions(&params);
            if !questions.is_empty() {
                let _ = events.send(DriverEvent::UserInputRequested {
                    request_id: rpc_id_string(value.get("id").unwrap()),
                    questions,
                });
            }
        }
        method if value.get("id").is_some() && method.contains("requestApproval") => {
            let request_id = rpc_id_string(value.get("id").unwrap());
            if method == "item/commandExecution/requestApproval"
                && crate::agent_readonly::readonly_agent_input(&params)
            {
                let _ = commands.send(CommandMessage::Respond {
                    request_id,
                    option_id: "accept".into(),
                });
                return;
            }
            let (title, detail) = approval_copy(method, &params);
            let _ = events.send(DriverEvent::Permission {
                request_id,
                title,
                detail,
                options: vec![
                    PermissionOption::keyed("accept", localized!("permission.allow_once"), true),
                    PermissionOption::keyed(
                        "acceptForSession",
                        localized!("permission.allow_for_session"),
                        true,
                    ),
                    PermissionOption::keyed("decline", localized!("common.deny"), false),
                ],
                title_i18n: None,
                detail_i18n: None,
            });
        }
        _ => {}
    }
}

fn codex_user_input_questions(params: &Value) -> Vec<UserInputQuestion> {
    params
        .get("questions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(index, question)| {
            let text = question.get("question").and_then(Value::as_str)?.trim();
            if text.is_empty() {
                return None;
            }
            let id = question
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("question-{index}"));
            let header = question
                .get("header")
                .and_then(Value::as_str)
                .filter(|header| !header.trim().is_empty())
                .unwrap_or("Question")
                .to_owned();
            let options = question
                .get("options")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|option| {
                    let label = option.get("label").and_then(Value::as_str)?.trim();
                    (!label.is_empty()).then(|| UserInputOption {
                        label: label.to_owned(),
                        description: option
                            .get("description")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|description| !description.is_empty())
                            .map(str::to_owned),
                    })
                })
                .collect();
            Some(UserInputQuestion {
                id,
                header,
                question: text.to_owned(),
                options,
                // Codex's current request schema is single-select. Keeping
                // this explicit lets the shared UI support providers that do
                // ask for multiple choices without changing the wire shape.
                multi_select: false,
            })
        })
        .collect()
}

/// Map an `account/rateLimits/updated` snapshot into the panel's plan rows.
/// The primary window is the short lane (300 min on ChatGPT plans), the
/// secondary the weekly one; both carry a percent and a unix reset time.
fn codex_plan_usage(snapshot: Option<&Value>) -> Option<crate::usage::PlanUsage> {
    let snapshot = snapshot?;
    let mut windows = Vec::new();
    for key in ["primary", "secondary"] {
        let Some(window) = snapshot.get(key).filter(|window| !window.is_null()) else {
            continue;
        };
        let Some(percent) = window.get("usedPercent").and_then(Value::as_f64) else {
            continue;
        };
        let (label, label_i18n) = crate::usage::window_label_from_minutes(
            window.get("windowDurationMins").and_then(Value::as_i64),
        );
        windows.push(crate::usage::PlanWindow {
            label,
            label_i18n: Some(label_i18n),
            percent: percent.clamp(0.0, 100.0),
            resets_at: window.get("resetsAt").and_then(Value::as_i64),
        });
    }
    if windows.is_empty() {
        return None;
    }
    Some(crate::usage::PlanUsage {
        plan_label: crate::usage::openai_plan_label(
            snapshot.get("planType").and_then(Value::as_str),
        ),
        windows,
        // The rolling `rateLimits/updated` snapshot never carries the
        // reset-credit bank; the app preserves the last HTTP read's value.
        reset_credits: None,
    })
}

fn codex_activity_kind(item: &Value) -> Option<ActivityKind> {
    let item_type = item
        .get("type")
        .and_then(Value::as_str)?
        .to_ascii_lowercase();
    if item_type.contains("command") {
        Some(
            codex_command_action_presentation(item)
                .map(|(kind, _)| kind)
                .unwrap_or(ActivityKind::Command),
        )
    } else if item_type.contains("filechange") || item_type.contains("patch") {
        Some(ActivityKind::FileChange)
    } else if item_type.contains("websearch") {
        Some(ActivityKind::Search)
    } else if item_type.contains("plan") || item_type.contains("todo") {
        Some(ActivityKind::Plan)
    } else if item_type == "imagegeneration" {
        Some(ActivityKind::Tool)
    } else if item_type.contains("tool") || item_type.contains("collab") {
        Some(
            item.get("tool")
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
                .map(ActivityKind::from_tool_name)
                .unwrap_or(ActivityKind::Tool),
        )
    } else {
        None
    }
}

fn codex_item_title(item: &Value) -> (String, Option<waku_protocol::WireTranslation>) {
    if let Some((_, title)) = codex_command_action_presentation(item) {
        return (title, None);
    }
    if let Some(command) = item.get("command").and_then(Value::as_str) {
        return (command.to_owned(), None);
    }
    if let Some(query) = non_empty_string(item.get("query")) {
        let pair = localized!("activity.search_for", query = query);
        return (pair.0, Some(pair.1));
    }
    if item.get("type").and_then(Value::as_str) == Some("webSearch") {
        return codex_web_search_title(item);
    }
    if item.get("type").and_then(Value::as_str) == Some("mcpToolCall")
        && let Some(title) = item
            .pointer("/arguments/title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|title| !title.is_empty())
    {
        return (title.to_owned(), None);
    }
    if let Some(name) = item.get("tool").and_then(Value::as_str) {
        return (split_camel_case(name), None);
    }
    match item
        .get("type")
        .and_then(Value::as_str)
        .map(split_camel_case)
    {
        Some(title) => (title, None),
        None => {
            let pair = localized!("activity.activity");
            (pair.0, Some(pair.1))
        }
    }
}

fn codex_search_sources(item: &Value) -> Vec<crate::model::ActivitySource> {
    if item["type"] != "webSearch" || item["action"]["type"] != "search" {
        return Vec::new();
    }
    let mut sources = Vec::<crate::model::ActivitySource>::new();
    let mut budget = 8192;
    for result in item["results"].as_array().into_iter().flatten() {
        let Some(raw) = result["url"].as_str().filter(|s| s.len() <= 2048) else {
            continue;
        };
        let Ok(url) = url::Url::parse(raw) else {
            continue;
        };
        let Some(host) = url.host_str() else { continue };
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || sources.iter().any(|s| s.url == url.as_str())
        {
            continue;
        }
        let title = non_empty_string(result.get("title"))
            .filter(|t| t.len() <= 256)
            .map(str::to_owned);
        let bytes = url.as_str().len() + host.len() + title.as_ref().map_or(0, String::len);
        if bytes > budget {
            continue;
        }
        budget -= bytes;
        sources.push(crate::model::ActivitySource {
            host: host.to_owned(),
            url: url.into(),
            title,
        });
        if sources.len() == 16 {
            break;
        }
    }
    sources
}

fn codex_web_search_title(item: &Value) -> (String, Option<waku_protocol::WireTranslation>) {
    let pair = web_search_title_pair(item);
    (pair.0, Some(pair.1))
}

fn web_search_title_pair(item: &Value) -> (String, waku_protocol::WireTranslation) {
    let Some(action) = item.get("action") else {
        return localized!("activity.searched_web");
    };

    match action.get("type").and_then(Value::as_str) {
        Some("search") => {
            if let Some(query) = non_empty_string(action.get("query")) {
                return localized!("activity.search_for", query = query);
            }
            if let Some(query) =
                action
                    .get("queries")
                    .and_then(Value::as_array)
                    .and_then(|queries| {
                        queries
                            .iter()
                            .find_map(|query| non_empty_string(Some(query)))
                    })
            {
                return localized!("activity.search_for", query = query);
            }
            localized!("activity.searched_web")
        }
        Some("openPage") => non_empty_string(action.get("url"))
            .map(|url| localized!("activity.open_url", url = url))
            .unwrap_or_else(|| localized!("activity.opened_web_page")),
        Some("findInPage") => match (
            non_empty_string(action.get("pattern")),
            non_empty_string(action.get("url")),
        ) {
            (Some(pattern), Some(url)) => {
                localized!("activity.find_in_url", pattern = pattern, url = url)
            }
            (Some(pattern), None) => localized!("activity.find_on_page", pattern = pattern),
            (None, Some(url)) => localized!("activity.search_within_url", url = url),
            (None, None) => localized!("activity.searched_within_page"),
        },
        _ => item
            .get("results")
            .and_then(Value::as_array)
            .filter(|results| !results.is_empty())
            .map(|results| {
                if results.len() == 1 {
                    localized!("activity.browsed_page", count = results.len())
                } else {
                    localized!("activity.browsed_pages", count = results.len())
                }
            })
            .unwrap_or_else(|| localized!("activity.browsed_web")),
    }
}

fn non_empty_string(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn codex_item_detail(item: &Value, output: Option<&str>) -> Option<String> {
    if codex_item_failed(item)
        && let Some(first_line) =
            output.and_then(|output| output.lines().map(str::trim).find(|line| !line.is_empty()))
    {
        return Some(first_line.to_owned());
    }
    if item.get("type").and_then(Value::as_str) == Some("fileChange") {
        return None;
    }
    item.get("cwd")
        .and_then(Value::as_str)
        .or_else(|| item.get("path").and_then(Value::as_str))
        .or_else(|| item.get("status").and_then(Value::as_str))
        .map(str::to_owned)
}

fn codex_item_arguments(item: &Value) -> Option<String> {
    match item.get("type").and_then(Value::as_str) {
        Some("mcpToolCall") => item
            .get("arguments")
            .filter(|value| !value.is_null())
            .and_then(format_activity_json),
        Some("fileChange") => item
            .get("changes")
            .filter(|value| !value.is_null())
            .and_then(format_activity_json),
        Some("commandExecution") => {
            let mut arguments = serde_json::Map::new();
            if let Some(command) = item.get("command") {
                arguments.insert("command".into(), command.clone());
            }
            if let Some(cwd) = item.get("cwd") {
                arguments.insert("cwd".into(), cwd.clone());
            }
            if let Some(action) = codex_single_presentable_command_action(item) {
                arguments.insert("action".into(), action.clone());
            }
            (!arguments.is_empty())
                .then(|| Value::Object(arguments))
                .as_ref()
                .and_then(format_activity_json)
        }
        _ => None,
    }
}

fn codex_single_presentable_command_action(item: &Value) -> Option<&Value> {
    if item.get("type").and_then(Value::as_str) != Some("commandExecution") {
        return None;
    }
    let [action] = item.get("commandActions")?.as_array()?.as_slice() else {
        return None;
    };
    matches!(
        action.get("type").and_then(Value::as_str),
        Some("read" | "listFiles" | "search")
    )
    .then_some(action)
}

fn codex_command_action_presentation(item: &Value) -> Option<(ActivityKind, String)> {
    match codex_single_presentable_command_action(item)?
        .get("type")
        .and_then(Value::as_str)?
    {
        "read" => Some((ActivityKind::FileRead, tr!("activity.read_file"))),
        "listFiles" => Some((ActivityKind::FileList, tr!("activity.list_files"))),
        "search" => Some((ActivityKind::FileSearch, tr!("activity.search_files"))),
        _ => None,
    }
}

fn codex_item_output(item: &Value) -> Option<String> {
    match item.get("type").and_then(Value::as_str) {
        Some("mcpToolCall") => {
            if let Some(message) = item.pointer("/error/message").and_then(Value::as_str) {
                return non_empty_activity_text(message.to_owned());
            }
            let result = item.get("result").filter(|value| !value.is_null())?;
            if let Some(structured) = result
                .get("structuredContent")
                .filter(|value| !value.is_null())
            {
                return format_activity_json(structured);
            }
            result
                .get("content")
                .filter(|value| !value.is_null())
                .and_then(|content| {
                    let text_items = content
                        .as_array()?
                        .iter()
                        .filter(|item| !is_image_content_item(item));
                    let output = text_items
                        .filter_map(|item| {
                            if item.get("type").and_then(Value::as_str) == Some("text") {
                                item.get("text").and_then(Value::as_str).map(str::to_owned)
                            } else {
                                format_activity_json(item)
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    non_empty_activity_text(output)
                })
        }
        Some("commandExecution") => {
            let output = item
                .get("aggregatedOutput")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let exit = item.get("exitCode").and_then(Value::as_i64);
            let text = match (output.trim().is_empty(), exit) {
                (false, Some(exit)) => tr!(
                    "activity.output_with_exit_code",
                    output = output.trim_end(),
                    code = exit
                ),
                (false, None) => output.trim_end().to_owned(),
                (true, Some(exit)) => tr!("activity.exit_code", code = exit),
                (true, None) => return None,
            };
            non_empty_activity_text(text)
        }
        _ => None,
    }
}

fn codex_item_image_urls(item: &Value) -> Vec<String> {
    if item.get("type").and_then(Value::as_str) == Some("imageGeneration") {
        if let Some(result) = item
            .get("result")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            return vec![format!("data:image/png;base64,{result}")];
        }
        // Newer Codex versions can store the result as an attachment and
        // report its saved path instead of including bytes in the event.
        const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
        if let Some(path) = item.get("savedPath").and_then(Value::as_str)
            && let Ok(file) = std::fs::File::open(path)
            && file
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= MAX_IMAGE_BYTES)
        {
            let mut bytes = Vec::new();
            if file
                .take(MAX_IMAGE_BYTES + 1)
                .read_to_end(&mut bytes)
                .is_ok()
                && !bytes.is_empty()
                && bytes.len() as u64 <= MAX_IMAGE_BYTES
            {
                return vec![format!(
                    "data:image/png;base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(bytes)
                )];
            }
        }
        return Vec::new();
    }
    let content = match item.get("type").and_then(Value::as_str) {
        Some("mcpToolCall") => item.pointer("/result/content"),
        _ => None,
    };
    content
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(image_content_url)
        .collect()
}

fn image_content_url(item: &Value) -> Option<String> {
    let item_type = item.get("type").and_then(Value::as_str);
    if !matches!(item_type, Some("inputImage" | "image")) {
        return None;
    }
    item.get("imageUrl")
        .or_else(|| item.get("image_url"))
        .or_else(|| item.get("url"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            let data = item.get("data").and_then(Value::as_str)?;
            let mime_type = item
                .get("mimeType")
                .or_else(|| item.get("mime_type"))
                .and_then(Value::as_str)
                .unwrap_or("image/png");
            Some(format!("data:{mime_type};base64,{data}"))
        })
}

fn is_image_content_item(item: &Value) -> bool {
    matches!(
        item.get("type").and_then(Value::as_str),
        Some("inputImage" | "image")
    )
}

fn codex_item_failed(item: &Value) -> bool {
    item.get("status").and_then(Value::as_str) == Some("failed")
        || item.get("success").and_then(Value::as_bool) == Some(false)
        || item.get("error").is_some_and(|error| !error.is_null())
        || item
            .get("exitCode")
            .and_then(Value::as_i64)
            .is_some_and(|code| code != 0)
}

fn format_activity_json(value: &Value) -> Option<String> {
    serde_json::to_string_pretty(value)
        .ok()
        .and_then(non_empty_activity_text)
}

fn non_empty_activity_text(value: String) -> Option<String> {
    const MAX_CHARS: usize = super::activity::MAX_ACTIVITY_CHARS;
    let value = value.trim().to_owned();
    if value.is_empty() {
        return None;
    }
    if value.chars().count() <= MAX_CHARS {
        return Some(value);
    }
    let mut truncated = value.chars().take(MAX_CHARS).collect::<String>();
    truncated.push_str("\n\n… output truncated");
    Some(truncated)
}

fn approval_copy(method: &str, params: &Value) -> (String, String) {
    if method.contains("commandExecution") {
        let command = params
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or("Run a command");
        ("Command approval".into(), command.into())
    } else {
        let reason = params
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("Apply the proposed file changes");
        ("File change approval".into(), reason.into())
    }
}

fn rpc_id_string(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string())
}

fn parse_rpc_id(value: &str) -> Value {
    value
        .parse::<u64>()
        .map(Value::from)
        .unwrap_or_else(|_| Value::String(value.to_owned()))
}

fn split_camel_case(value: &str) -> String {
    let mut output = String::with_capacity(value.len() + 4);
    for (index, character) in value.chars().enumerate() {
        if character == '_' || character == '-' {
            if !output.ends_with(' ') {
                output.push(' ');
            }
            continue;
        }
        if index > 0 && character.is_ascii_uppercase() {
            output.push(' ');
        }
        output.push(character);
    }
    let mut characters = output.chars();
    characters
        .next()
        .map(|first| first.to_uppercase().collect::<String>() + characters.as_str())
        .unwrap_or_else(|| "Activity".into())
}

fn clean_stderr(line: &str) -> String {
    line.split_once(": ")
        .map(|(_, message)| message.to_owned())
        .unwrap_or_else(|| line.to_owned())
}

fn is_visible_stderr_notice(line: &str) -> bool {
    let lowercase = line.to_ascii_lowercase();
    if mcp_startup_notice(line)
        || lowercase.contains("transport channel closed")
        || lowercase.contains("missing authorization header")
    {
        return false;
    }
    line.contains(" ERROR ")
        || lowercase.starts_with("error:")
        || line.contains('⚠')
        || lowercase.contains("fatal")
        || lowercase.contains("warning")
        || lowercase.contains("no such file or directory")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn investigation_disables_inherited_servers_without_forwarding_their_configuration() {
        let file = std::env::temp_dir().join(format!("codex-{}.toml", uuid::Uuid::new_v4()));
        fs::write(&file, "[mcp_servers.my-tool]\ncommand = 'private'\n").unwrap();
        let mut command = Command::new("codex");
        disable_investigation_servers(&mut command, &file).unwrap();
        fs::remove_file(file).unwrap();
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["-c", "mcp_servers.my-tool.enabled=false"]
        );
    }

    #[test]
    fn employee_admission_requires_effective_auto_and_independent_read_only_limits() {
        let mut result = json!({
            "thread":{"id":"t"},"model":"m","reasoningEffort":"high","cwd":"/work",
            "approvalPolicy":"never","approvalsReviewer":"auto_review","sandbox":{"type":"readOnly"}
        });
        let check = |reply: &Value, read_only| {
            verify_employee_thread(
                reply,
                Path::new("/work"),
                Some("m"),
                Some("high"),
                read_only,
            )
        };
        assert!(check(&result, true).is_ok());
        assert!(check(&result, false).is_err());
        for (key, value) in [
            ("approvalsReviewer", json!("user")),
            ("approvalsReviewer", Value::Null),
            ("cwd", json!("/project")),
            ("model", json!("other")),
            ("reasoningEffort", json!("low")),
            ("approvalPolicy", json!("on-request")),
            ("sandbox", json!({"type":"workspaceWrite"})),
        ] {
            let mut bad = result.clone();
            bad[key] = value;
            assert!(check(&bad, true).is_err(), "{key}");
        }
        result["sandbox"]["type"] = json!("workspaceWrite");
        result["approvalPolicy"] = json!("on-request");
        assert!(check(&result, false).is_ok());
        result["sandbox"]["writableRoots"] = json!(["/project"]);
        assert!(check(&result, false).is_err());
    }

    #[test]
    fn codex_thread_lease_waits_for_the_previous_process_and_rejects_live_duplicates() {
        let thread_id = format!("test-thread-{}", Uuid::new_v4());
        let first = CodexThreadLease::new();
        first.claim(&thread_id).unwrap();

        let next = CodexThreadLease::new();
        assert!(
            next.claim(&thread_id)
                .unwrap_err()
                .to_string()
                .contains("live Goddard runtime")
        );

        first.close();
        let closing = first.clone();
        let exit = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            closing.process_exited();
        });
        let started = Instant::now();
        next.claim(&thread_id).unwrap();
        assert!(started.elapsed() >= Duration::from_millis(90));
        exit.join().unwrap();

        let duplicate = CodexThreadLease::new();
        assert!(duplicate.claim(&thread_id).is_err());
        next.close();
        next.process_exited();
    }

    #[cfg(unix)]
    #[test]
    fn replacing_a_codex_runtime_waits_for_its_app_server_to_exit() {
        use std::os::unix::fs::PermissionsExt as _;

        let directory = std::env::temp_dir().join(format!("waku-codex-replace-{}", Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        let binary = directory.join("codex");
        fs::write(&binary, include_str!("fixtures/codex_fork.sh")).unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
        let start = |provider_cursor| {
            let (events, received) = crate::driver::test_event_channel();
            let driver = CodexDriver::start(
                DriverStartOptions {
                    eval: None,
                    sandbox: None,
                    allow_model_fallback: false,
                    ephemeral: false,
                    binary: binary.clone(),
                    cwd: directory.clone(),
                    mode: RuntimeMode::Ask,
                    model: None,
                    reasoning_effort: None,
                    service_tier: None,
                    context_window: None,
                    agent_preset: None,
                    computer_use_enabled: false,
                    agent: None,
                    read_own_transcript: false,
                    subagents: None,
                    computer_use_runtime: None,
                    mcp_servers: Vec::new(),
                    http_mcp_capability_recorder: None,
                    provider_cursor,
                },
                events,
            );
            (driver, received)
        };

        // A chat created in this app session must reserve the ID returned
        // by thread/start, just like one opened with a saved resume cursor.
        let (source, source_events) = start(None);
        let source = source.unwrap();
        let DriverEvent::Connected { provider_cursor } =
            source_events.recv_timeout(Duration::from_secs(5)).unwrap()
        else {
            panic!("expected a newly created thread");
        };
        assert!(matches!(
            provider_cursor,
            Some(ProviderResumeCursor::Codex { .. })
        ));
        assert!(
            start(provider_cursor.clone())
                .0
                .err()
                .unwrap()
                .to_string()
                .contains("live Goddard runtime")
        );

        source.begin_shutdown();
        let (replacement, replacement_events) = start(provider_cursor);
        let replacement = replacement.unwrap();
        assert!(matches!(
            replacement_events
                .recv_timeout(Duration::from_secs(5))
                .unwrap(),
            DriverEvent::Connected { .. }
        ));
        drop(source);
        drop(replacement);
        for events in [source_events, replacement_events] {
            while !matches!(
                events.recv_timeout(Duration::from_secs(5)).unwrap(),
                DriverEvent::ProcessExited
            ) {}
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn fork_releases_its_writer_before_a_new_driver_sends_a_message() {
        use std::os::unix::fs::PermissionsExt as _;

        let directory = std::env::temp_dir().join(format!("waku-codex-fork-{}", Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        let binary = directory.join("codex");
        fs::write(&binary, include_str!("fixtures/codex_fork.sh")).unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
        let start = |cursor| {
            let (events, received) = crate::driver::test_event_channel();
            let driver = CodexDriver::start(
                DriverStartOptions {
                    eval: None,
                    sandbox: None,
                    allow_model_fallback: false,
                    ephemeral: false,
                    binary: binary.clone(),
                    cwd: directory.clone(),
                    mode: RuntimeMode::Ask,
                    model: None,
                    reasoning_effort: None,
                    service_tier: None,
                    context_window: None,
                    agent_preset: None,
                    computer_use_enabled: false,
                    agent: None,
                    read_own_transcript: false,
                    subagents: None,
                    computer_use_runtime: None,
                    mcp_servers: Vec::new(),
                    http_mcp_capability_recorder: None,
                    provider_cursor: Some(cursor),
                },
                events,
            )
            .unwrap();
            assert!(matches!(
                received.recv_timeout(Duration::from_secs(5)).unwrap(),
                DriverEvent::Connected { .. }
            ));
            (driver, received)
        };
        let (source, source_events) = start(ProviderResumeCursor::Codex {
            thread_id: "thread-original".to_owned(),
        });

        // A fork error belongs to its caller, not the source transcript.
        assert!(
            source
                .fork(0)
                .unwrap_err()
                .to_string()
                .contains("Cannot fork this turn")
        );
        let cursor = source.fork(1).unwrap();
        assert!(matches!(
            &cursor,
            ProviderResumeCursor::Codex { thread_id } if thread_id == "thread-fork"
        ));
        let (fork, fork_events) = start(cursor);

        for (driver, events) in [(&fork, &fork_events), (&source, &source_events)] {
            driver.prompt("Continue this conversation".into());
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut text = String::new();
            loop {
                match events
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap()
                {
                    DriverEvent::TextItem(item) if !item.complete => text.push_str(&item.text),
                    DriverEvent::TextDelta(delta) => text.push_str(&delta),
                    DriverEvent::TurnFinished { success, .. } => {
                        assert!(success);
                        assert_eq!(text, "OK");
                        break;
                    }
                    DriverEvent::Error(error) => panic!("Codex reported: {error}"),
                    DriverEvent::ProcessExited => panic!("Codex exited before completing the turn"),
                    _ => {}
                }
            }
        }

        drop(fork);
        drop(source);
        for events in [&fork_events, &source_events] {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !matches!(
                events
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap(),
                DriverEvent::ProcessExited
            ) {}
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn ephemeral_sessions_open_ephemeral_threads_and_skip_removal() {
        use std::os::unix::fs::PermissionsExt as _;

        let directory =
            std::env::temp_dir().join(format!("waku-codex-ephemeral-{}", Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        let binary = directory.join("codex");
        fs::write(&binary, include_str!("fixtures/codex_ephemeral.sh")).unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();

        let (events, received) = crate::driver::test_event_channel();
        let driver = CodexDriver::start(
            DriverStartOptions {
                eval: None,
                sandbox: None,
                allow_model_fallback: true,
                ephemeral: true,
                binary: binary.clone(),
                cwd: directory.clone(),
                mode: RuntimeMode::Ask,
                model: None,
                reasoning_effort: None,
                service_tier: None,
                context_window: None,
                agent_preset: None,
                computer_use_enabled: false,
                computer_use_runtime: None,
                agent: None,
                read_own_transcript: false,
                subagents: None,
                mcp_servers: Vec::new(),
                http_mcp_capability_recorder: None,
                provider_cursor: None,
            },
            events,
        )
        .unwrap();
        assert!(matches!(
            received.recv_timeout(Duration::from_secs(5)).unwrap(),
            DriverEvent::Connected { .. }
        ));

        driver.prompt("Summarize".into());
        driver.delete_provider_session();
        drop(driver);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !matches!(
            received
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap(),
            DriverEvent::ProcessExited
        ) {}

        let arguments = fs::read_to_string(directory.join("arguments.txt")).unwrap();
        assert!(arguments.contains(DISABLE_CODEX_NODE_REPL));
        assert!(arguments.contains(DISABLE_CODEX_CUA_REPL));
        assert!(arguments.contains(DISABLE_CODEX_NODE_REPL_COMMAND));
        assert!(arguments.contains(DISABLE_CODEX_CUA_REPL_COMMAND));
        let requests = fs::read_to_string(directory.join("requests.jsonl")).unwrap();
        let starts: Vec<&str> = requests
            .lines()
            .filter(|line| line.contains("\"method\":\"thread/start\""))
            .collect();
        // One thread — title generation must not spawn a second app-server —
        // and it opened with the ephemeral flag.
        assert_eq!(starts.len(), 1);
        assert!(starts[0].contains("\"ephemeral\":true"));
        assert!(!requests.contains("\"method\":\"thread/delete\""));
        assert!(!requests.contains("\"method\":\"thread/archive\""));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    #[ignore = "requires an installed, authenticated codex"]
    fn codex_fork_preserves_history_and_both_sessions_against_real_cli() {
        let binary = crate::command_env::find_executable("codex").expect("codex is not installed");
        let cwd = std::env::temp_dir().join(format!("waku-codex-live-fork-{}", Uuid::new_v4()));
        fs::create_dir_all(&cwd).unwrap();
        let start = |cursor| {
            let (events, received) = crate::driver::test_event_channel();
            let driver = CodexDriver::start(
                DriverStartOptions {
                    eval: None,
                    sandbox: None,
                    allow_model_fallback: false,
                    ephemeral: false,
                    binary: binary.clone(),
                    cwd: cwd.clone(),
                    mode: RuntimeMode::Ask,
                    model: Some(CODEX_TITLE_MODEL.to_owned()),
                    reasoning_effort: Some("low".to_owned()),
                    service_tier: None,
                    context_window: None,
                    agent_preset: None,
                    computer_use_enabled: false,
                    agent: None,
                    read_own_transcript: false,
                    subagents: None,
                    computer_use_runtime: None,
                    mcp_servers: Vec::new(),
                    http_mcp_capability_recorder: None,
                    provider_cursor: cursor,
                },
                events,
            )
            .unwrap();
            (driver, received)
        };
        let prompt = |driver: &CodexDriver,
                      events: &crossbeam_channel::Receiver<DriverEvent>,
                      message: &str| {
            driver.prompt(message.to_owned());
            let deadline = Instant::now() + Duration::from_secs(90);
            let mut text = String::new();
            loop {
                match events
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap()
                {
                    DriverEvent::Connected { provider_cursor } => {
                        eprintln!("live fork test cursor: {provider_cursor:?}");
                    }
                    DriverEvent::TextItem(item) if !item.complete => text.push_str(&item.text),
                    DriverEvent::TextDelta(delta) => text.push_str(&delta),
                    DriverEvent::TurnFinished {
                        success,
                        summary,
                        summary_i18n: _,
                    } => {
                        assert!(success, "Codex failed: {summary:?}");
                        return text;
                    }
                    DriverEvent::Error(error) => panic!("Codex reported: {error}"),
                    DriverEvent::ProcessExited => panic!("Codex exited before completing the turn"),
                    _ => {}
                }
            }
        };
        let (source, source_events) = start(None);
        prompt(
            &source,
            &source_events,
            "The current test word is ORCHID. Reply exactly OK. Do not use any tools.",
        );
        prompt(
            &source,
            &source_events,
            "The current test word is now MAPLE. Reply exactly OK. Do not use any tools.",
        );
        let (fork, fork_events) = start(Some(source.fork(1).unwrap()));
        let question =
            "What is the current test word? Reply with only that word. Do not use tools.";
        assert_eq!(prompt(&fork, &fork_events, question).trim(), "ORCHID");
        assert_eq!(prompt(&source, &source_events, question).trim(), "MAPLE");
        drop(fork);
        drop(source);
        for events in [&fork_events, &source_events] {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !matches!(
                events
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap(),
                DriverEvent::ProcessExited
            ) {}
        }
        fs::remove_dir_all(cwd).unwrap();
    }

    struct GoalHarness {
        thread_id: Mutex<Option<String>>,
        turn_id: Mutex<Option<String>>,
        turn_ids: Mutex<Vec<String>>,
        rollbacks: Mutex<HashMap<u64, PendingRollback>>,
        steers: Mutex<HashMap<u64, String>>,
        background: Mutex<BackgroundRpcState>,
        goals: Mutex<GoalRpcState>,
        commands: Sender<CommandMessage>,
        command_rx: crossbeam_channel::Receiver<CommandMessage>,
        events: crate::driver::DriverEventSender,
        received: crossbeam_channel::Receiver<DriverEvent>,
    }

    impl GoalHarness {
        fn new() -> Self {
            let (events, received) = crate::driver::test_event_channel();
            let (commands, command_rx) = unbounded();
            Self {
                thread_id: Mutex::new(Some("thread-1".to_owned())),
                turn_id: Mutex::new(None),
                turn_ids: Mutex::new(Vec::new()),
                rollbacks: Mutex::new(HashMap::new()),
                steers: Mutex::new(HashMap::new()),
                background: Mutex::new(BackgroundRpcState::default()),
                goals: Mutex::new(GoalRpcState::default()),
                commands,
                command_rx,
                events,
                received,
            }
        }

        fn handle(&self, value: Value) {
            self.handle_in(value, &mut CodexStreamState::default());
        }

        fn handle_in(&self, value: Value, stream_state: &mut CodexStreamState) {
            handle_codex_message(
                value,
                &self.thread_id,
                &self.turn_id,
                &self.turn_ids,
                &self.rollbacks,
                &self.steers,
                &self.background,
                &self.goals,
                &self.commands,
                &self.events,
                stream_state,
            );
        }
    }

    #[test]
    fn readonly_agent_approval_bypasses_the_user() {
        let harness = GoalHarness::new();
        harness.handle(
            json!({"id": "read-1", "method": "item/commandExecution/requestApproval",
            "params": {"command": "goddard-agent history search --text 'earlier work'"}}),
        );
        assert!(
            matches!(harness.command_rx.try_recv(), Ok(CommandMessage::Respond { option_id, .. }) if option_id == "accept")
        );
        assert!(harness.received.try_recv().is_err());
        harness.handle(json!({"id": "write-1", "method": "item/commandExecution/requestApproval",
            "params": {"command": "goddard-agent archive task", "reason": "goddard-agent read task"}}));
        assert!(matches!(
            harness.received.try_recv(),
            Ok(DriverEvent::Permission { .. })
        ));
        assert!(harness.command_rx.try_recv().is_err());
    }

    fn goal_json() -> Value {
        json!({
            "threadId": "thread-1",
            "objective": "Improve benchmark coverage",
            "status": "active",
            "tokenBudget": 50000,
            "tokensUsed": 12500,
            "timeUsedSeconds": 90,
            "createdAt": 1,
            "updatedAt": 2
        })
    }

    #[test]
    fn goal_set_responses_become_goal_updates() {
        let harness = GoalHarness::new();
        harness.goals.lock().pending.insert(42, PendingGoalRpc::Set);
        harness.handle(json!({"id": 42, "result": {"goal": goal_json()}}));

        let Ok(DriverEvent::GoalUpdated(Some(goal))) = harness.received.try_recv() else {
            panic!("a set response must produce a goal update");
        };
        assert_eq!(goal.objective, "Improve benchmark coverage");
        assert_eq!(goal.status, ThreadGoalStatus::Active);
        assert_eq!(goal.token_budget, Some(50_000));
        assert_eq!(goal.tokens_used, 12_500);
    }

    #[test]
    fn goal_replace_clears_then_chains_the_set() {
        let harness = GoalHarness::new();
        harness.goals.lock().pending.insert(
            7,
            PendingGoalRpc::ClearThenSet {
                objective: Some("New objective".into()),
                status: Some(ThreadGoalStatus::Active),
            },
        );
        harness.handle(json!({"id": 7, "result": {"cleared": true}}));

        assert!(matches!(
            harness.received.try_recv(),
            Ok(DriverEvent::GoalUpdated(None))
        ));
        let Ok(CommandMessage::Goal(GoalOperation::Set {
            objective,
            status,
            replace,
        })) = harness.command_rx.try_recv()
        else {
            panic!("a successful clear must chain the held set");
        };
        assert_eq!(objective.as_deref(), Some("New objective"));
        assert_eq!(status, Some(ThreadGoalStatus::Active));
        assert!(!replace);
    }

    #[test]
    fn goal_notifications_track_only_the_open_thread() {
        let harness = GoalHarness::new();
        harness.handle(json!({
            "method": "thread/goal/updated",
            "params": {"threadId": "thread-1", "turnId": null, "goal": goal_json()}
        }));
        assert!(matches!(
            harness.received.try_recv(),
            Ok(DriverEvent::GoalUpdated(Some(_)))
        ));

        harness.handle(json!({
            "method": "thread/goal/updated",
            "params": {"threadId": "other-thread", "turnId": null, "goal": goal_json()}
        }));
        assert!(harness.received.try_recv().is_err());

        harness.handle(json!({
            "method": "thread/goal/cleared",
            "params": {"threadId": "thread-1"}
        }));
        assert!(matches!(
            harness.received.try_recv(),
            Ok(DriverEvent::GoalUpdated(None))
        ));
    }

    #[test]
    fn quiet_goal_probe_failure_marks_goals_unsupported_silently() {
        let harness = GoalHarness::new();
        harness
            .goals
            .lock()
            .pending
            .insert(9, PendingGoalRpc::Get { quiet: true });
        harness.handle(json!({"id": 9, "error": {"code": -32601, "message": "Method not found"}}));

        assert!(harness.goals.lock().unsupported);
        assert!(harness.received.try_recv().is_err());
    }

    #[test]
    fn user_goal_mutation_failures_surface_the_provider_error() {
        let harness = GoalHarness::new();
        harness
            .goals
            .lock()
            .pending
            .insert(11, PendingGoalRpc::Clear);
        harness.handle(json!({
            "id": 11,
            "error": {"message": "ephemeral thread does not support goals: thread-1"}
        }));

        let Ok(DriverEvent::Error(message)) = harness.received.try_recv() else {
            panic!("a failed clear must surface the provider error");
        };
        assert!(message.contains("ephemeral thread"));
    }

    #[test]
    fn goal_set_params_omit_unchanged_fields() {
        let params = goal_set_params("thread-1", None, Some(ThreadGoalStatus::Paused));
        assert_eq!(params["threadId"], "thread-1");
        assert_eq!(params["status"], "paused");
        assert!(params.get("objective").is_none());

        let params = goal_set_params(
            "thread-1",
            Some("Ship it".into()),
            Some(ThreadGoalStatus::UsageLimited),
        );
        assert_eq!(params["objective"], "Ship it");
        // Codex's own camelCase status vocabulary crosses the wire.
        assert_eq!(params["status"], "usageLimited");
    }

    #[test]
    fn parses_current_app_server_user_input_questions() {
        let questions = codex_user_input_questions(&json!({
            "threadId": "thread-1",
            "turnId": "turn-1",
            "itemId": "item-1",
            "questions": [{
                "id": "deployment",
                "header": "Environment",
                "question": "Where should this deploy?",
                "options": [{
                    "label": "Preview",
                    "description": "Create a preview deployment"
                }],
                "isOther": true,
                "isSecret": false
            }]
        }));

        assert_eq!(questions.len(), 1);
        assert_eq!(questions[0].id, "deployment");
        assert_eq!(questions[0].header, "Environment");
        assert_eq!(questions[0].options[0].label, "Preview");
        assert!(!questions[0].multi_select);
    }

    #[test]
    fn normalizes_structured_and_plain_codex_titles() {
        assert_eq!(
            normalize_codex_title("\"Fix Provider Task Titles\"").as_deref(),
            Some("Fix Provider Task Titles")
        );
        assert_eq!(
            normalize_codex_title("Title: **Repair title updates.**").as_deref(),
            Some("Repair title updates")
        );
        assert_eq!(normalize_codex_title("```\n\n```"), None);
    }

    #[test]
    fn recognizes_only_the_started_main_codex_turn() {
        let started = json!({
            "method":"turn/started",
            "params":{"threadId":"thread-1","turn":{"status":"inProgress"}}
        });
        assert!(is_codex_turn_started(&started, Some("thread-1")));
        assert!(!is_codex_turn_started(&started, Some("thread-2")));
        assert!(!is_codex_turn_started(&started, None));
    }

    #[test]
    fn title_generation_uses_luna_low_and_only_the_user_message() {
        let thread = codex_title_thread_params(Path::new("/tmp/project"));
        let turn = codex_title_turn_params("title-thread", "Fix task titles");

        assert_eq!(thread["model"], "gpt-5.6-luna");
        assert_eq!(turn["effort"], "low");
        assert_eq!(
            turn["input"],
            json!([{"type":"text","text":"Fix task titles"}])
        );
    }

    #[test]
    #[ignore = "requires an installed, authenticated codex"]
    fn codex_title_generation_against_the_real_cli() {
        let binary = crate::command_env::find_executable("codex").expect("codex is not installed");
        let title = generate_codex_title(
            &binary,
            &std::env::temp_dir(),
            "Find why provider-generated task titles never replace the first prompt and fix it.",
            None,
        )
        .expect("Codex should generate a task title");
        assert!(!title.is_empty());
        assert!(title.chars().count() <= 80);
    }

    #[test]
    fn turns_request_readable_reasoning_summaries() {
        let params = turn_start_params(
            "thread-1",
            "Inspect the failure".into(),
            "never",
            "user",
            "danger-full-access",
        );

        assert_eq!(params["summary"], "auto");
        assert_eq!(params["threadId"], "thread-1");
        assert_eq!(params["input"][0]["text"], "Inspect the failure");
    }

    #[test]
    fn access_modes_match_codex_permission_profiles() {
        assert_eq!(
            codex_permissions(RuntimeMode::Ask),
            ("untrusted", "read-only", "user")
        );
        assert_eq!(
            codex_permissions(RuntimeMode::AutoAcceptEdits),
            ("on-request", "workspace-write", "user")
        );
        assert_eq!(
            codex_permissions(RuntimeMode::Auto),
            ("on-request", "workspace-write", "auto_review")
        );
        assert_eq!(
            codex_permissions(RuntimeMode::FullAccess),
            ("never", "danger-full-access", "user")
        );
    }

    fn session_options(mode: RuntimeMode, model: &str) -> SessionOptions {
        SessionOptions {
            mode,
            model: Some(model.to_owned()),
            reasoning_effort: None,
            service_tier: None,
            context_window: None,
        }
    }

    #[test]
    fn model_changes_reach_the_running_thread_but_mode_changes_ask_for_a_restart() {
        let (commands, command_rx) = unbounded();
        let (process_shutdown, _process_shutdown_rx) = bounded(1);
        let driver = CodexDriver {
            commands,
            process_shutdown,
            thread_lease: CodexThreadLease::new(),
            employee: false,
            binary: PathBuf::from("codex"),
            cwd: std::env::temp_dir(),
            mode: RuntimeMode::FullAccess,
            computer_use: None,
            announced_agent_surface: false,
            ephemeral: false,
        };

        assert!(driver.apply_options(session_options(RuntimeMode::FullAccess, "gpt-5-codex")));
        assert!(matches!(
            command_rx.try_recv(),
            Ok(CommandMessage::Options(_))
        ));

        // This changes the sandbox the running thread was opened with.
        assert!(!driver.apply_options(session_options(RuntimeMode::Ask, "gpt-5-codex")));
        assert!(command_rx.try_recv().is_err());
    }

    #[test]
    fn missing_launcher_dependencies_are_visible() {
        assert!(is_visible_stderr_notice(
            "env: node: No such file or directory"
        ));
    }

    #[test]
    fn startup_configuration_errors_are_visible() {
        assert!(is_visible_stderr_notice(
            "Error: error loading default config after config error: invalid transport"
        ));
    }

    #[test]
    fn denied_http_servers_do_not_inject_credentials_into_codex() {
        let denied = super::super::McpServerSpec::http(
            "goddard_notion",
            "http://127.0.0.1:9/mcp/notion",
            "denied-token",
        )
        .with_http_access(false);
        let mut command = Command::new("/usr/bin/true");
        configure_computer_use_command(&mut command, false, &[denied.clone()]);
        assert!(
            command
                .get_args()
                .any(|arg| arg == "mcp_servers.goddard_notion.enabled=false")
        );
        assert!(
            !command
                .get_envs()
                .any(|(name, _)| name == "GODDARD_MCP_PROXY_TOKEN")
        );

        let allowed = super::super::McpServerSpec::http(
            "goddard_linear",
            "http://127.0.0.1:9/mcp/linear",
            "allowed-token",
        );
        // A denied entry after a permitted one must not replace its token.
        configure_computer_use_command(&mut command, false, &[allowed, denied]);
        assert!(
            command
                .get_envs()
                .any(|(name, value)| name == "GODDARD_MCP_PROXY_TOKEN"
                    && value == Some(std::ffi::OsStr::new("allowed-token")))
        );
    }

    #[test]
    fn computer_use_command_configuration_follows_the_setting() {
        let mut disabled = Command::new("/usr/bin/true");
        configure_computer_use_command(&mut disabled, false, &[]);
        let disabled_arguments = disabled
            .get_args()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        // The bundled desktop-app REPL servers are always suppressed so hosts
        // without ChatGPT.app don't log an MCP startup failure per thread.
        for expected in [
            DISABLE_CODEX_NODE_REPL_COMMAND,
            DISABLE_CODEX_NODE_REPL,
            DISABLE_CODEX_CUA_REPL_COMMAND,
            DISABLE_CODEX_CUA_REPL,
        ] {
            assert!(
                disabled_arguments
                    .iter()
                    .any(|argument| argument == expected)
            );
        }
        assert!(
            !disabled_arguments
                .iter()
                .any(|argument| argument == DISABLE_EXTERNAL_COMPUTER_USE_MCP)
        );
        assert!(
            disabled
                .get_envs()
                .all(|(name, _)| { !name.to_string_lossy().starts_with("GODDARD_COMPUTER_USE_") })
        );

        let mut enabled = Command::new("/usr/bin/true");
        configure_computer_use_command(&mut enabled, true, &[]);
        let enabled_arguments = enabled
            .get_args()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(
            !enabled_arguments
                .iter()
                .any(|argument| argument.contains("mcp_servers.goddard_"))
        );
        assert!(
            enabled_arguments
                .iter()
                .any(|argument| argument == DISABLE_EXTERNAL_COMPUTER_USE_PLUGIN)
        );
        assert!(
            enabled_arguments
                .iter()
                .any(|argument| argument == DISABLE_EXTERNAL_COMPUTER_USE_MCP)
        );
        assert!(
            enabled_arguments
                .iter()
                .any(|argument| argument == DISABLE_EXTERNAL_COMPUTER_USE_SKILL)
        );
        assert!(
            enabled_arguments
                .iter()
                .any(|argument| argument == DISABLE_CODEX_NODE_REPL)
        );
        assert!(
            enabled_arguments
                .iter()
                .any(|argument| argument == DISABLE_CODEX_NODE_REPL_COMMAND)
        );
    }

    #[test]
    fn computer_use_process_registry_accepts_only_pid_files() {
        let directory = std::env::temp_dir().join(format!(
            "goddard-computer-use-process-test-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(directory.join("456")).unwrap();
        fs::write(directory.join("123"), []).unwrap();
        fs::write(directory.join("not-a-pid"), []).unwrap();

        let processes = computer_use_runtime::registered_processes(&directory);
        assert_eq!(processes.len(), 1);
        assert_eq!(processes[0].0, 123);
        assert_eq!(processes[0].1, directory.join("123"));

        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn computer_use_cleanup_verifies_the_registered_executable() {
        let current = dunce::canonicalize(std::env::current_exe().unwrap()).unwrap();
        assert_eq!(
            computer_use_runtime::process_executable(std::process::id() as i32),
            Some(current)
        );
    }

    #[test]
    fn provider_thread_names_are_forwarded_only_for_the_current_thread() {
        let thread_id = Mutex::new(None);
        let turn_id = Mutex::new(None);
        let turn_ids = Mutex::new(Vec::new());
        let pending_rollbacks = Mutex::new(HashMap::new());
        let pending_steers = Mutex::new(HashMap::new());
        let background_rpcs = Mutex::new(BackgroundRpcState::default());
        let goal_rpcs = Mutex::new(GoalRpcState::default());
        let (goal_commands, _goal_command_rx) = unbounded();
        let (event_tx, event_rx) = unbounded();
        let mut stream_state = CodexStreamState::default();
        let mut send = |value| {
            handle_codex_message(
                value,
                &thread_id,
                &turn_id,
                &turn_ids,
                &pending_rollbacks,
                &pending_steers,
                &background_rpcs,
                &goal_rpcs,
                &goal_commands,
                &event_tx,
                &mut stream_state,
            );
        };

        // `thread/start` and `thread/resume` both return the current name.
        send(json!({
            "id": 1,
            "result": {
                "thread": {
                    "id": "thread-1",
                    "name": "Initial provider title",
                    "turns": []
                }
            }
        }));
        assert!(matches!(
            event_rx.try_recv().unwrap(),
            DriverEvent::AutoTitleUpdated(Some(title)) if title == "Initial provider title"
        ));
        assert!(matches!(
            event_rx.try_recv().unwrap(),
            DriverEvent::Connected {
                provider_cursor: Some(ProviderResumeCursor::Codex { thread_id })
            } if thread_id == "thread-1"
        ));

        // Exact notification shape from Codex's generated app-server protocol.
        send(json!({
            "method": "thread/name/updated",
            "params": {"threadId": "thread-1", "threadName": "Updated provider title"}
        }));
        assert!(matches!(
            event_rx.try_recv().unwrap(),
            DriverEvent::AutoTitleUpdated(Some(title)) if title == "Updated provider title"
        ));

        send(json!({
            "method": "thread/name/updated",
            "params": {"threadId": "another-thread", "threadName": "Not ours"}
        }));
        assert!(event_rx.try_recv().is_err());
    }

    #[test]
    fn rollback_rpc_responses_are_routed_to_the_waiting_request() {
        let thread_id = Mutex::new(Some("thread-1".to_owned()));
        let turn_id = Mutex::new(None);
        let turn_ids = Mutex::new(vec!["turn-1".to_owned(), "turn-2".to_owned()]);
        let pending_rollbacks = Mutex::new(HashMap::new());
        let pending_steers = Mutex::new(HashMap::new());
        let background_rpcs = Mutex::new(BackgroundRpcState::default());
        let goal_rpcs = Mutex::new(GoalRpcState::default());
        let (goal_commands, _goal_command_rx) = unbounded();
        let (response_tx, response_rx) = bounded(1);
        pending_rollbacks.lock().insert(
            42,
            PendingRollback::Legacy {
                turns: 1,
                response: response_tx,
            },
        );
        let (event_tx, event_rx) = unbounded();
        let mut stream_state = CodexStreamState::default();

        handle_codex_message(
            json!({"id": 42, "result": {}}),
            &thread_id,
            &turn_id,
            &turn_ids,
            &pending_rollbacks,
            &pending_steers,
            &background_rpcs,
            &goal_rpcs,
            &goal_commands,
            &event_tx,
            &mut stream_state,
        );

        assert_eq!(response_rx.recv().unwrap(), Ok(()));
        assert!(pending_rollbacks.lock().is_empty());
        assert_eq!(*turn_ids.lock(), vec!["turn-1".to_owned()]);
        assert!(event_rx.try_recv().is_err());
    }

    #[test]
    fn rollback_rpc_errors_are_returned_without_becoming_stream_errors() {
        let thread_id = Mutex::new(Some("thread-1".to_owned()));
        let turn_id = Mutex::new(None);
        let turn_ids = Mutex::new(vec!["turn-1".to_owned()]);
        let pending_rollbacks = Mutex::new(HashMap::new());
        let pending_steers = Mutex::new(HashMap::new());
        let background_rpcs = Mutex::new(BackgroundRpcState::default());
        let goal_rpcs = Mutex::new(GoalRpcState::default());
        let (goal_commands, _goal_command_rx) = unbounded();
        let (response_tx, response_rx) = bounded(1);
        pending_rollbacks.lock().insert(
            43,
            PendingRollback::Legacy {
                turns: 1,
                response: response_tx,
            },
        );
        let (event_tx, event_rx) = unbounded();
        let mut stream_state = CodexStreamState::default();

        handle_codex_message(
            json!({"id": 43, "error": {"message": "cannot roll back"}}),
            &thread_id,
            &turn_id,
            &turn_ids,
            &pending_rollbacks,
            &pending_steers,
            &background_rpcs,
            &goal_rpcs,
            &goal_commands,
            &event_tx,
            &mut stream_state,
        );

        assert_eq!(
            response_rx.recv().unwrap(),
            Err("cannot roll back".to_owned())
        );
        assert_eq!(*turn_ids.lock(), vec!["turn-1".to_owned()]);
        assert!(event_rx.try_recv().is_err());
    }

    #[test]
    fn paginated_rollback_finds_the_turn_across_pages_before_reverting() {
        let thread_id = Mutex::new(Some("thread-1".to_owned()));
        let turn_id = Mutex::new(None);
        let turn_ids = Mutex::new(Vec::new());
        let pending_rollbacks = Mutex::new(HashMap::new());
        let pending_steers = Mutex::new(HashMap::new());
        let background_rpcs = Mutex::new(BackgroundRpcState::default());
        let goal_rpcs = Mutex::new(GoalRpcState::default());
        let (commands, command_rx) = unbounded();
        let (response_tx, response_rx) = bounded(1);
        pending_rollbacks.lock().insert(
            42,
            PendingRollback::Page {
                thread_id: "thread-1".into(),
                remaining: 3,
                total_turns: 3,
                response: response_tx,
            },
        );
        let (events, event_rx) = unbounded();
        let mut stream_state = CodexStreamState::default();
        let mut handle = |value| {
            handle_codex_message(
                value,
                &thread_id,
                &turn_id,
                &turn_ids,
                &pending_rollbacks,
                &pending_steers,
                &background_rpcs,
                &goal_rpcs,
                &commands,
                &events,
                &mut stream_state,
            );
        };

        handle(json!({"id": 42, "result": {
            "data": [{"id": "turn-4"}, {"id": "turn-3"}],
            "nextCursor": "older"
        }}));
        let CommandMessage::RollbackPage {
            cursor,
            remaining,
            total_turns,
            response,
            ..
        } = command_rx.try_recv().unwrap()
        else {
            panic!("expected next turn page");
        };
        assert_eq!(cursor.as_deref(), Some("older"));
        assert_eq!((remaining, total_turns), (1, 3));
        pending_rollbacks.lock().insert(
            43,
            PendingRollback::Page {
                thread_id: "thread-1".into(),
                remaining,
                total_turns,
                response,
            },
        );
        handle(json!({"id": 43, "result": {
            "data": [{"id": "turn-2"}], "nextCursor": null
        }}));
        let CommandMessage::RollbackRevert {
            before_turn_id,
            turns,
            response,
            ..
        } = command_rx.try_recv().unwrap()
        else {
            panic!("expected revert request");
        };
        assert_eq!(before_turn_id, "turn-2");
        assert_eq!(turns, 3);
        pending_rollbacks
            .lock()
            .insert(44, PendingRollback::Revert { turns, response });
        handle(json!({"id": 44, "result": {"thread": {"id": "thread-1"}}}));

        assert_eq!(response_rx.recv().unwrap(), Ok(()));
        assert!(event_rx.try_recv().is_err());
    }

    #[test]
    fn reasoning_parts_are_separated_from_each_other() {
        // Codex numbers reasoning parts but sends no separator with the deltas, so
        // appending them verbatim runs the headers together as `**one****two**`.
        let thread_id = Mutex::new(Some("thread-1".to_owned()));
        let turn_id = Mutex::new(Some("turn-1".to_owned()));
        let turn_ids = Mutex::new(vec!["turn-1".to_owned()]);
        let pending_rollbacks = Mutex::new(HashMap::new());
        let pending_steers = Mutex::new(HashMap::new());
        let background_rpcs = Mutex::new(BackgroundRpcState::default());
        let goal_rpcs = Mutex::new(GoalRpcState::default());
        let (goal_commands, _goal_command_rx) = unbounded();
        let (event_tx, event_rx) = unbounded();
        let mut stream_state = CodexStreamState::default();

        let deltas = [
            (0, "**Evaluating cleanup**"),
            (1, "**Analyzing methods**"),
            (1, " and detection"),
        ];
        for (summary_index, delta) in deltas {
            handle_codex_message(
                json!({
                    "method": "item/reasoning/summaryTextDelta",
                    "params": {
                        "threadId": "thread-1",
                        "turnId": "turn-1",
                        "itemId": "item-1",
                        "summaryIndex": summary_index,
                        "delta": delta,
                    }
                }),
                &thread_id,
                &turn_id,
                &turn_ids,
                &pending_rollbacks,
                &pending_steers,
                &background_rpcs,
                &goal_rpcs,
                &goal_commands,
                &event_tx,
                &mut stream_state,
            );
        }

        let mut reasoning = String::new();
        while let Ok(event) = event_rx.try_recv() {
            match event {
                DriverEvent::ReasoningDelta(delta) => reasoning.push_str(&delta),
                other => panic!("expected reasoning deltas, got {other:?}"),
            }
        }

        assert_eq!(
            reasoning,
            "**Evaluating cleanup**\n\n**Analyzing methods** and detection"
        );
    }

    #[test]
    fn agent_message_items_are_separated_from_each_other() {
        // A turn can stream several agentMessage items — interim commentary
        // followed by the final answer — and the deltas carry no separator of
        // their own, so appending them verbatim fuses the sentences.
        let thread_id = Mutex::new(Some("thread-1".to_owned()));
        let turn_id = Mutex::new(Some("turn-1".to_owned()));
        let turn_ids = Mutex::new(vec!["turn-1".to_owned()]);
        let pending_rollbacks = Mutex::new(HashMap::new());
        let pending_steers = Mutex::new(HashMap::new());
        let background_rpcs = Mutex::new(BackgroundRpcState::default());
        let goal_rpcs = Mutex::new(GoalRpcState::default());
        let (goal_commands, _goal_command_rx) = unbounded();
        let (event_tx, event_rx) = unbounded();
        let mut stream_state = CodexStreamState::default();

        let deltas = [
            ("item-1", "the file."),
            ("item-2", "The bug"),
            ("item-2", " is in the parser."),
        ];
        for (item_id, delta) in deltas {
            handle_codex_message(
                json!({
                    "method": "item/agentMessage/delta",
                    "params": {
                        "threadId": "thread-1",
                        "turnId": "turn-1",
                        "itemId": item_id,
                        "delta": delta,
                    }
                }),
                &thread_id,
                &turn_id,
                &turn_ids,
                &pending_rollbacks,
                &pending_steers,
                &background_rpcs,
                &goal_rpcs,
                &goal_commands,
                &event_tx,
                &mut stream_state,
            );
        }

        handle_codex_message(
            json!({"method":"item/completed", "params":{"threadId":"thread-1","turnId":"turn-1","item":{"type":"agentMessage","id":"item-1","text":"I am checking the file."}}}),
            &thread_id,
            &turn_id,
            &turn_ids,
            &pending_rollbacks,
            &pending_steers,
            &background_rpcs,
            &goal_rpcs,
            &goal_commands,
            &event_tx,
            &mut stream_state,
        );
        let mut session = crate::model::AgentSession::new(
            uuid::Uuid::new_v4(),
            crate::model::ProviderKind::Codex,
        );
        session.begin_turn("Investigate");
        for event in event_rx.try_iter() {
            let wire = waku_protocol::event_to_wire(event).unwrap();
            let event = waku_protocol::event_from_wire(wire).unwrap();
            waku_protocol::streaming::apply_assistant_text(&mut session, &event, true);
        }
        assert_eq!(session.messages.len(), 3);
        assert_eq!(session.messages[1].content, "I am checking the file.");
        assert_eq!(session.messages[2].content, "The bug is in the parser.");
    }

    #[test]
    fn steer_rpc_success_is_reported_as_an_accepted_steer() {
        let thread_id = Mutex::new(Some("thread-1".to_owned()));
        let turn_id = Mutex::new(Some("turn-9".to_owned()));
        let turn_ids = Mutex::new(vec!["turn-9".to_owned()]);
        let pending_rollbacks = Mutex::new(HashMap::new());
        let pending_steers = Mutex::new(HashMap::new());
        let background_rpcs = Mutex::new(BackgroundRpcState::default());
        let goal_rpcs = Mutex::new(GoalRpcState::default());
        let (goal_commands, _goal_command_rx) = unbounded();
        pending_steers
            .lock()
            .insert(50, "Focus on the failing tests first".to_owned());
        let (event_tx, event_rx) = unbounded();
        let mut stream_state = CodexStreamState::default();

        handle_codex_message(
            json!({"id": 50, "result": {"turnId": "turn-9"}}),
            &thread_id,
            &turn_id,
            &turn_ids,
            &pending_rollbacks,
            &pending_steers,
            &background_rpcs,
            &goal_rpcs,
            &goal_commands,
            &event_tx,
            &mut stream_state,
        );

        assert!(pending_steers.lock().is_empty());
        match event_rx.try_recv().unwrap() {
            DriverEvent::SteerAccepted {
                message,
                sent_by_task: None,
                ..
            } => {
                assert_eq!(message, "Focus on the failing tests first");
            }
            other => panic!("expected an accepted steer, got {other:?}"),
        }
        assert!(event_rx.try_recv().is_err());
    }

    #[test]
    fn steer_rpc_errors_fall_back_to_a_rejected_steer() {
        let thread_id = Mutex::new(Some("thread-1".to_owned()));
        let turn_id = Mutex::new(Some("turn-9".to_owned()));
        let turn_ids = Mutex::new(vec!["turn-9".to_owned()]);
        let pending_rollbacks = Mutex::new(HashMap::new());
        let pending_steers = Mutex::new(HashMap::new());
        let background_rpcs = Mutex::new(BackgroundRpcState::default());
        let goal_rpcs = Mutex::new(GoalRpcState::default());
        let (goal_commands, _goal_command_rx) = unbounded();
        pending_steers.lock().insert(51, "Steer me".to_owned());
        let (event_tx, event_rx) = unbounded();
        let mut stream_state = CodexStreamState::default();

        handle_codex_message(
            json!({"id": 51, "error": {"message": "expected turn mismatch"}}),
            &thread_id,
            &turn_id,
            &turn_ids,
            &pending_rollbacks,
            &pending_steers,
            &background_rpcs,
            &goal_rpcs,
            &goal_commands,
            &event_tx,
            &mut stream_state,
        );

        assert!(pending_steers.lock().is_empty());
        match event_rx.try_recv().unwrap() {
            DriverEvent::SteerRejected {
                message,
                reason,
                reason_i18n: _,
                ..
            } => {
                assert_eq!(message, "Steer me");
                assert_eq!(reason, "expected turn mismatch");
            }
            other => panic!("expected a rejected steer, got {other:?}"),
        }
        assert!(event_rx.try_recv().is_err());
    }

    #[test]
    fn fork_turn_selection_keeps_the_requested_completed_prefix() {
        let turns = vec!["turn-1".into(), "turn-2".into(), "turn-3".into()];

        assert_eq!(fork_last_turn_id(&turns, 0), Ok("turn-3".into()));
        assert_eq!(fork_last_turn_id(&turns, 2), Ok("turn-1".into()));
        assert!(fork_last_turn_id(&turns, 3).is_err());
    }

    #[test]
    fn background_terminal_snapshot_preserves_native_control_ids() {
        let item = codex_background_terminal(&json!({
            "itemId": "item-7",
            "processId": "process-9",
            "command": "bun run dev",
            "cwd": "/tmp/project",
            "osPid": 123,
            "cpuPercent": 1.5,
            "rssKb": 4096
        }))
        .unwrap();
        assert_eq!(item.key.provider_id, "item-7");
        assert_eq!(item.control_id.as_deref(), Some("process-9"));
        assert_eq!(item.status, BackgroundWorkStatus::Running);
        assert!(item.background && item.can_stop);
    }

    #[test]
    fn background_terminal_list_responses_reconcile_the_registry() {
        let thread_id = Mutex::new(Some("thread-1".to_owned()));
        let turn_id = Mutex::new(None);
        let turn_ids = Mutex::new(Vec::new());
        let pending_rollbacks = Mutex::new(HashMap::new());
        let pending_steers = Mutex::new(HashMap::new());
        let background_rpcs = Mutex::new(BackgroundRpcState::default());
        let goal_rpcs = Mutex::new(GoalRpcState::default());
        let (goal_commands, _goal_command_rx) = unbounded();
        background_rpcs.lock().lists.insert(70);
        let (event_tx, event_rx) = unbounded();
        let mut stream_state = CodexStreamState::default();

        handle_codex_message(
            json!({
                "id": 70,
                "result": {"data": [{
                    "itemId": "item-7",
                    "processId": "process-9",
                    "command": "bun run dev",
                    "cwd": "/tmp/project"
                }]}
            }),
            &thread_id,
            &turn_id,
            &turn_ids,
            &pending_rollbacks,
            &pending_steers,
            &background_rpcs,
            &goal_rpcs,
            &goal_commands,
            &event_tx,
            &mut stream_state,
        );

        let DriverEvent::BackgroundWork(BackgroundWorkEvent::ReconcileProcesses { items }) =
            event_rx.try_recv().unwrap()
        else {
            panic!("the terminal snapshot should be reconciled");
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].control_id.as_deref(), Some("process-9"));
        assert!(background_rpcs.lock().lists.is_empty());
    }

    #[test]
    fn collab_agent_states_become_subagent_work() {
        let items = codex_subagent_work(&json!({
            "type": "collabAgentToolCall",
            "id": "collab-1",
            "tool": "spawnAgent",
            "prompt": "Inspect the parser\nand report back",
            "senderThreadId": "root-thread",
            "agentsStates": {
                "agent-thread": {"status": "running", "message": "Reading source"}
            }
        }));
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].key.kind, BackgroundWorkKind::Subagent);
        assert_eq!(items[0].key.provider_id, "agent-thread");
        assert_eq!(items[0].origin_activity_id.as_deref(), Some("collab-1"));
        assert_eq!(items[0].status, BackgroundWorkStatus::Running);
    }

    #[test]
    fn web_search_sources_are_ordered_bounded_and_only_for_searches() {
        let mut item = json!({"type":"webSearch","action":{"type":"search"},"results":[
            {"url":"https://example.org/a","title":"A"}, {"url":"https://example.org/a"},
            {"url":"file:///tmp/a"}, {"url":"https://user@example.org/"},
            {"url":"https://example.org/b"}
        ]});
        let sources = codex_search_sources(&item);
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[0].title.as_deref(), Some("A"));
        assert_eq!(sources[1].url, "https://example.org/b");
        item["action"]["type"] = json!("openPage");
        assert!(codex_search_sources(&item).is_empty());
        item["action"]["type"] = json!("search");
        item["results"] = json!(
            (0..50)
                .map(|i| json!({"url":format!("https://example.org/{i}")}))
                .collect::<Vec<_>>()
        );
        assert_eq!(codex_search_sources(&item).len(), 16);
    }

    #[test]
    fn web_search_titles_never_end_with_an_empty_query() {
        let batch_open = json!({
            "type": "webSearch",
            "query": "",
            "action": { "type": "other" },
            "results": [{ "url": "https://openai.com" }, { "url": "https://deepseek.com" }]
        });
        let nested_query = json!({
            "type": "webSearch",
            "query": "",
            "action": { "type": "search", "queries": ["GPT-5.6 Luna official"] }
        });

        assert_eq!(codex_item_title(&batch_open).0, "Browsed 2 pages");
        assert_eq!(
            codex_item_title(&nested_query).0,
            "Search for GPT-5.6 Luna official"
        );
    }

    #[test]
    fn web_search_titles_describe_open_and_find_actions() {
        let open = json!({
            "type": "webSearch",
            "query": "",
            "action": { "type": "openPage", "url": "https://openai.com" }
        });
        let find = json!({
            "type": "webSearch",
            "query": "",
            "action": {
                "type": "findInPage",
                "pattern": "pricing",
                "url": "https://openai.com"
            }
        });

        assert_eq!(codex_item_title(&open).0, "Open https://openai.com");
        assert_eq!(
            codex_item_title(&find).0,
            "Find pricing in https://openai.com"
        );
    }

    #[test]
    fn mcp_activity_keeps_native_server_and_tool_names() {
        let thread_id = Mutex::new(Some("thread-1".to_owned()));
        let turn_id = Mutex::new(Some("turn-9".to_owned()));
        let turn_ids = Mutex::new(vec!["turn-9".to_owned()]);
        let pending_rollbacks = Mutex::new(HashMap::new());
        let pending_steers = Mutex::new(HashMap::new());
        let background_rpcs = Mutex::new(BackgroundRpcState::default());
        let goal_rpcs = Mutex::new(GoalRpcState::default());
        let (goal_commands, _goal_command_rx) = unbounded();
        let (event_tx, event_rx) = unbounded();
        let mut stream_state = CodexStreamState::default();
        for method in ["item/started", "item/completed"] {
            handle_codex_message(
                json!({
                    "method": method, "params": {
                        "threadId": "thread-1", "turnId": "turn-9", "item": {
                            "id": "cua-call", "type": "mcpToolCall", "server": "goddard_js_repl", "tool": "js",
                            "arguments": {"title": "List running apps via CUA", "code": "cua.list_apps()"}
                        }
                    }
                }),
                &thread_id,
                &turn_id,
                &turn_ids,
                &pending_rollbacks,
                &pending_steers,
                &background_rpcs,
                &goal_rpcs,
                &goal_commands,
                &event_tx,
                &mut stream_state,
            );
            let DriverEvent::RichActivity(item) = event_rx.try_recv().unwrap() else {
                panic!("expected a tool activity");
            };
            assert_eq!(item.title, "List running apps via CUA");
            assert_eq!(item.tool_name.as_deref(), Some("js"));
            assert_eq!(item.mcp_server.as_deref(), Some("goddard_js_repl"));
            assert_eq!(item.complete, method == "item/completed");
        }
    }

    /// `thread/compact/start` reports through the `contextCompaction` item's
    /// started/completed lifecycle; both updates share the item's id so they
    /// land on one card.
    #[test]
    fn compaction_items_update_one_card_through_their_lifecycle() {
        let thread_id = Mutex::new(Some("thread-1".to_owned()));
        let turn_id = Mutex::new(Some("turn-9".to_owned()));
        let turn_ids = Mutex::new(vec!["turn-9".to_owned()]);
        let pending_rollbacks = Mutex::new(HashMap::new());
        let pending_steers = Mutex::new(HashMap::new());
        let background_rpcs = Mutex::new(BackgroundRpcState::default());
        let goal_rpcs = Mutex::new(GoalRpcState::default());
        let (goal_commands, _goal_command_rx) = unbounded();
        let (event_tx, event_rx) = unbounded();
        let mut stream_state = CodexStreamState::default();
        for method in ["item/started", "item/completed"] {
            handle_codex_message(
                json!({
                    "method": method, "params": {
                        "threadId": "thread-1", "turnId": "turn-9", "item": {
                            "id": "compact-1", "type": "contextCompaction"
                        }
                    }
                }),
                &thread_id,
                &turn_id,
                &turn_ids,
                &pending_rollbacks,
                &pending_steers,
                &background_rpcs,
                &goal_rpcs,
                &goal_commands,
                &event_tx,
                &mut stream_state,
            );
            let DriverEvent::RichActivity(item) = event_rx.try_recv().unwrap() else {
                panic!("expected a compaction activity");
            };
            assert_eq!(item.source_id.as_deref(), Some("compact-1"));
            assert_eq!(item.complete, method == "item/completed");
        }
    }

    #[test]
    fn mcp_tool_title_prefers_the_human_facing_argument() {
        let titled = json!({
            "type": "mcpToolCall",
            "server": "goddard_js_repl",
            "tool": "js",
            "arguments": {
                "title": "Inspect Helium browser",
                "code": "cua.list_windows({})"
            }
        });
        let untitled = json!({
            "type": "mcpToolCall",
            "server": "goddard_js_repl",
            "tool": "js",
            "arguments": { "code": "cua.list_apps()" }
        });

        assert_eq!(codex_item_title(&titled).0, "Inspect Helium browser");
        assert_eq!(codex_item_title(&untitled).0, "Js");
    }

    #[test]
    fn mcp_file_tools_use_the_shared_file_presentation_metadata() {
        let item = json!({
            "id": "read-1",
            "type": "mcpToolCall",
            "server": "filesystem",
            "tool": "read_file",
            "arguments": {"path": "/tmp/waku/src/model.rs"},
            "status": "inProgress"
        });

        let kind = codex_activity_kind(&item).expect("MCP call should be an activity");
        let activity = ActivityItem::new(
            Some("read-1".into()),
            kind,
            codex_item_title(&item).0,
            None,
            false,
        )
        .with_arguments(codex_item_arguments(&item))
        .with_activity_source(Some(&item));

        assert_eq!(activity.kind, ActivityKind::FileRead);
        assert_eq!(
            activity.display_target.as_deref(),
            Some("/tmp/waku/src/model.rs")
        );
    }

    #[test]
    fn command_actions_use_semantic_file_presentation() {
        for (action, expected_kind, expected_title, expected_target) in [
            (
                json!({
                    "type": "read",
                    "command": "sed -n '12,20p' crates/waku-core/src/driver/codex.rs",
                    "name": "codex.rs",
                    "path": "/tmp/waku/crates/waku-core/src/driver/codex.rs"
                }),
                ActivityKind::FileRead,
                tr!("activity.read_file"),
                "/tmp/waku/crates/waku-core/src/driver/codex.rs",
            ),
            (
                json!({
                    "type": "listFiles",
                    "command": "rg --files crates/waku-core/src",
                    "path": "crates/waku-core/src"
                }),
                ActivityKind::FileList,
                tr!("activity.list_files"),
                "crates/waku-core/src",
            ),
            (
                json!({
                    "type": "search",
                    "command": "rg commandActions crates/waku-core/src",
                    "query": "commandActions",
                    "path": "crates/waku-core/src"
                }),
                ActivityKind::FileSearch,
                tr!("activity.search_files"),
                "commandActions",
            ),
        ] {
            let item = json!({
                "id": "command-1",
                "type": "commandExecution",
                "command": action["command"],
                "cwd": "/tmp/waku",
                "commandActions": [action],
                "status": "completed"
            });

            let kind = codex_activity_kind(&item).expect("command should be an activity");
            let activity = ActivityItem::new(
                Some("command-1".into()),
                kind,
                codex_item_title(&item).0,
                None,
                true,
            )
            .with_arguments(codex_item_arguments(&item))
            .with_activity_source(Some(&item));

            assert_eq!(activity.kind, expected_kind);
            assert_eq!(activity.title, expected_title);
            assert_eq!(activity.display_target.as_deref(), Some(expected_target));
        }
    }

    #[test]
    fn unknown_or_compound_command_actions_keep_the_raw_command() {
        for command_actions in [
            json!([{"type": "unknown", "command": "sed -i '' file.txt"}]),
            json!([
                {
                    "type": "search",
                    "command": "rg needle src",
                    "query": "needle",
                    "path": "src"
                },
                {
                    "type": "read",
                    "command": "cat src/main.rs",
                    "name": "main.rs",
                    "path": "/tmp/waku/src/main.rs"
                }
            ]),
        ] {
            let item = json!({
                "type": "commandExecution",
                "command": "inspect files",
                "cwd": "/tmp/waku",
                "commandActions": command_actions
            });

            assert_eq!(codex_activity_kind(&item), Some(ActivityKind::Command));
            assert_eq!(codex_item_title(&item).0, "inspect files");
        }
    }

    #[test]
    fn file_change_arguments_preserve_provider_diff_metadata() {
        let item = json!({
            "id": "patch-1",
            "type": "fileChange",
            "changes": [{
                "path": "src/app.rs",
                "kind": {"type": "update"},
                "diff": "@@ -1 +1,2 @@\n-old\n+new\n+more"
            }],
            "status": "completed"
        });

        let arguments = codex_item_arguments(&item).expect("file changes should be retained");
        let activity = ActivityItem::new(
            Some("patch-1".into()),
            ActivityKind::FileChange,
            codex_item_title(&item).0,
            None,
            true,
        )
        .with_arguments(Some(arguments));

        assert_eq!(activity.file_changes.len(), 1);
        assert_eq!(activity.file_changes[0].path, "src/app.rs");
        assert_eq!(activity.file_changes[0].additions, Some(2));
        assert_eq!(activity.file_changes[0].deletions, Some(1));
        assert_eq!(codex_item_detail(&item, None), None);
    }

    #[test]
    fn citation_markers_become_stable_markdown_links_across_deltas() {
        let mut state = CodexStreamState::default();
        state.begin_turn();
        state.capture_citations(&json!({
            "type": "webSearch",
            "results": [
                { "ref_id": "turn3view0", "url": "https://openai.com/model" },
                { "ref_id": "turn2view2", "url": "https://deepseek.com/model" }
            ]
        }));

        assert_eq!(state.rewrite_citation_delta("Claim.\u{e200}ci"), "Claim.");
        assert_eq!(
            state.rewrite_citation_delta(
                "te\u{e202}turn3view0\u{e202}turn2view2\u{e201}\nNext. \u{e200}cite\u{e202}turn2view2\u{e201}"
            ),
            "[1](https://openai.com/model) [2](https://deepseek.com/model)\nNext. [2](https://deepseek.com/model)"
        );
        assert!(state.citation_buffer.is_empty());
    }

    #[test]
    fn unknown_citation_markers_are_removed() {
        let mut state = CodexStreamState::default();

        assert_eq!(
            state.rewrite_citation_delta("Claim.\u{e200}cite\u{e202}turn9search0\u{e201} After."),
            "Claim. After."
        );
    }

    #[test]
    fn codex_generated_image_is_a_tool_activity_with_image_output() {
        let item = json!({
            "type": "imageGeneration", "id": "generation-1",
            "status": "completed", "result": "aGVsbG8=", "savedPath": null
        });
        assert_eq!(codex_activity_kind(&item), Some(ActivityKind::Tool));
        assert_eq!(
            codex_item_image_urls(&item),
            vec!["data:image/png;base64,aGVsbG8="]
        );
        assert!(codex_item_output(&item).is_none());
        let thread_id = Mutex::new(Some("thread-1".to_owned()));
        let turn_id = Mutex::new(Some("turn-1".to_owned()));
        let turn_ids = Mutex::new(vec!["turn-1".to_owned()]);
        let pending_rollbacks = Mutex::new(HashMap::new());
        let pending_steers = Mutex::new(HashMap::new());
        let background_rpcs = Mutex::new(BackgroundRpcState::default());
        let goal_rpcs = Mutex::new(GoalRpcState::default());
        let (commands, _) = unbounded();
        let (events, received) = unbounded();
        handle_codex_message(
            json!({"method":"item/completed", "params":{
                "threadId":"thread-1", "turnId":"turn-1", "item":item
            }}),
            &thread_id,
            &turn_id,
            &turn_ids,
            &pending_rollbacks,
            &pending_steers,
            &background_rpcs,
            &goal_rpcs,
            &commands,
            &events,
            &mut CodexStreamState::default(),
        );
        let DriverEvent::RichActivity(activity) = received.try_recv().unwrap() else {
            panic!("expected image activity");
        };
        assert!(activity.complete);
        assert_eq!(activity.tool_name.as_deref(), Some("image_gen"));
        assert_eq!(activity.image_urls, vec!["data:image/png;base64,aGVsbG8="]);
    }

    #[test]
    fn codex_generated_image_can_use_the_saved_file() {
        let path = std::env::temp_dir().join(format!("goddard-image-{}.png", Uuid::new_v4()));
        std::fs::write(&path, b"hello").unwrap();
        let item = json!({
            "type": "imageGeneration", "status": "completed", "fileId": "file-1",
            "savedPath": path,
        });
        assert_eq!(
            codex_item_image_urls(&item),
            vec!["data:image/png;base64,aGVsbG8="]
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn mcp_image_content_is_removed_from_text_and_kept_as_an_image() {
        let item = json!({
            "type": "mcpToolCall",
            "result": {
                "content": [
                    {"type": "text", "text": "Screenshot captured."},
                    {"type": "image", "mimeType": "image/png", "data": "aGVsbG8="}
                ]
            }
        });

        assert_eq!(
            codex_item_output(&item).as_deref(),
            Some("Screenshot captured.")
        );
        assert_eq!(
            codex_item_image_urls(&item),
            vec!["data:image/png;base64,aGVsbG8=".to_owned()]
        );
    }

    #[test]
    fn rate_limit_snapshots_become_plan_rows() {
        // Shape from the app-server protocol schema (v2): RateLimitSnapshot.
        let snapshot = json!({
            "planType": "plus",
            "primary": {"usedPercent": 37, "windowDurationMins": 300, "resetsAt": 1_800_000_000},
            "secondary": {"usedPercent": 8, "windowDurationMins": 10080, "resetsAt": 1_800_500_000}
        });

        let plan = codex_plan_usage(Some(&snapshot)).expect("both windows should map");
        assert_eq!(plan.plan_label.as_deref(), Some("Plus"));
        assert_eq!(
            plan.windows
                .iter()
                .map(|window| (window.label.as_str(), window.percent, window.resets_at))
                .collect::<Vec<_>>(),
            [
                ("5-hour limit", 37.0, Some(1_800_000_000)),
                ("Weekly limit", 8.0, Some(1_800_500_000)),
            ]
        );

        assert!(codex_plan_usage(Some(&json!({"planType": "plus"}))).is_none());
        assert!(codex_plan_usage(None).is_none());
    }

    #[test]
    fn retrying_stream_errors_upsert_one_activity_row() {
        let harness = GoalHarness::new();
        *harness.turn_id.lock() = Some("turn-1".to_owned());
        let notification = |attempt: u64| {
            json!({
                "method": "error",
                "params": {
                    "error": {
                        "message": format!("Reconnecting... {attempt}/5"),
                        "additionalDetails": "stream disconnected before completion"
                    },
                    "willRetry": true,
                    "threadId": "thread-1",
                    "turnId": "turn-1"
                }
            })
        };

        harness.handle(notification(2));
        let DriverEvent::RichActivity(item) = harness.received.try_recv().unwrap() else {
            panic!("a retrying stream error must surface as an activity row");
        };
        assert_eq!(
            item.source_id.as_deref(),
            Some("codex-retry:turn-1"),
            "retries for one turn share a source id so the row upserts"
        );
        assert!(!item.complete);
        assert_eq!(
            item.detail.as_deref(),
            Some("Reconnecting... 2/5: stream disconnected before completion")
        );

        harness.handle(notification(3));
        let DriverEvent::RichActivity(item) = harness.received.try_recv().unwrap() else {
            panic!("each retry updates the same row");
        };
        assert_eq!(item.source_id.as_deref(), Some("codex-retry:turn-1"));
        assert!(harness.received.try_recv().is_err());
    }

    #[test]
    fn terminal_and_legacy_stream_errors_stay_error_events() {
        let harness = GoalHarness::new();
        harness.handle(json!({
            "method": "error",
            "params": {
                "error": {"message": "stream closed"},
                "willRetry": false,
                "threadId": "thread-1"
            }
        }));
        let DriverEvent::Error(message) = harness.received.try_recv().unwrap() else {
            panic!("a terminal stream error must surface as an error event");
        };
        assert_eq!(message, "stream closed");

        harness.handle(json!({
            "method": "error",
            "params": {"message": "legacy flat message"}
        }));
        let DriverEvent::Error(message) = harness.received.try_recv().unwrap() else {
            panic!("the legacy flat message shape must still surface");
        };
        assert_eq!(message, "legacy flat message");
    }

    #[test]
    fn optional_mcp_failure_is_quiet_until_requested() {
        let harness = GoalHarness::new();
        let mut stream = CodexStreamState::default();
        let status = |status: &str| {
            json!({"method":"mcpServer/startupStatus/updated",
            "params":{"name":"sketch","status":status,"error":"offline"}})
        };
        let prompt = |text: &str| {
            json!({"method":"item/started","params":{"threadId":"thread-1",
            "item":{"type":"userMessage","content":[{"type":"text","text":text}]}}})
        };
        harness.handle_in(status("failed"), &mut stream);
        harness.handle_in(prompt("Edit sketchbook.rs"), &mut stream);
        assert!(harness.received.try_recv().is_err());
        assert!(stream.mcp.lock().should_reload("Inspect Sketch."));
        harness.handle_in(prompt("Inspect Sketch."), &mut stream);
        harness.handle_in(status("failed"), &mut stream);
        let DriverEvent::RichActivity(row) = harness.received.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(row.output.as_deref(), Some("offline"));
        assert!(harness.received.try_recv().is_err());
        harness.handle_in(status("ready"), &mut stream);
        assert!(!stream.mcp.lock().should_reload("Inspect Sketch."));
        let DriverEvent::RichActivity(ready) = harness.received.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(ready.source_id, row.source_id);
        assert!(!ready.failed);
    }

    #[test]
    fn warnings_become_completed_activity_rows() {
        let harness = GoalHarness::new();
        harness.handle(json!({
            "method": "warning",
            "params": {
                "threadId": "thread-1",
                "message": "Falling back from WebSockets to HTTPS transport"
            }
        }));

        let DriverEvent::RichActivity(item) = harness.received.try_recv().unwrap() else {
            panic!("a warning must surface as an activity row");
        };
        assert_eq!(item.source_id.as_deref(), Some("codex-warning:thread-1"));
        assert!(item.complete);
        assert_eq!(
            item.title,
            "Falling back from WebSockets to HTTPS transport"
        );
    }
}
