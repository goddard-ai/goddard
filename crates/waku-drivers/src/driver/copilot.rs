//! GitHub Copilot sessions through the official `github-copilot-sdk` crate.
//!
//! The SDK owns the `copilot --server --stdio` process lifecycle and the
//! JSON-RPC plumbing other drivers hand-roll: one session per task, events on
//! `session.subscribe()`, and focused handler traits for the requests the CLI
//! delegates to its host. The driver shape still matches the rest of this
//! module — a dedicated thread owns a current-thread Tokio runtime, commands
//! go in through a channel, and `DriverEvent`s come out.
//!
//! The SDK's `Client` can multiplex sessions on one process; this driver still
//! keeps one client per session so `Drop` maps to "this task's runtime is
//! gone" the way every other transport's does.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::thread;

use anyhow::{Context as _, anyhow};
use async_trait::async_trait;
use github_copilot_sdk::handler::{
    ExitPlanModeHandler, ExitPlanModeResult, PermissionHandler, PermissionResult, UserInputHandler,
    UserInputResponse,
};
use github_copilot_sdk::rpc::{
    ModelSwitchToRequest, PermissionDecision, PermissionDecisionApproveForSession,
    PermissionDecisionApproveForSessionApproval,
    PermissionDecisionApproveForSessionApprovalCommands,
    PermissionDecisionApproveForSessionApprovalRead,
    PermissionDecisionApproveForSessionApprovalWrite,
};
use github_copilot_sdk::session_events::{
    AssistantMessageData, AssistantMessageDeltaData, AssistantReasoningDeltaData, ContextTier,
    SessionEventType, SessionIdleData, SessionTitleChangedData, SessionUsageInfoData,
    SubagentCompletedData, SubagentConfiguredData, SubagentFailedData, SubagentStartedData,
    ToolExecutionCompleteData, ToolExecutionStartData,
};
use github_copilot_sdk::types::{
    Attachment, DeliveryMode, ExitPlanModeData, McpHttpServerConfig, McpServerConfig,
    McpStdioServerConfig, MessageOptions, PermissionRequestData, PermissionRequestKind, RequestId,
    ResumeSessionConfig, SessionConfig, SessionEvent, SessionId, SystemMessageConfig,
};
use github_copilot_sdk::{CliProgram, Client, ClientInfo, ClientOptions};
use parking_lot::Mutex;
use serde_json::Value;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;

use super::activity;
use crate::driver::{
    AgentSurfaceDelivery, DriverControl, DriverEventSender, DriverEventSink, DriverStartOptions,
    SessionOptions,
};
use crate::model::{
    ActivityKind, BackgroundWorkEvent, BackgroundWorkItem, BackgroundWorkKind,
    BackgroundWorkStatus, DriverEvent, MessageAttachment, PermissionOption, ProviderResumeCursor,
    RuntimeMode, UserInputAnswer, UserInputOption, UserInputQuestion,
};

const OPTIONS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

enum CommandMessage {
    Prompt {
        text: String,
        attachments: Vec<MessageAttachment>,
    },
    Steer {
        text: String,
        attachments: Vec<MessageAttachment>,
    },
    Cancel,
    /// Model, reasoning effort, and context tier ride one `session.set_model`
    /// call; the mode half lives in the handler's shared state.
    ApplyOptions {
        options: SessionOptions,
        reply: crossbeam_channel::Sender<bool>,
    },
    Shutdown,
}

/// State shared between the driver's synchronous `DriverControl` face and the
/// async handlers running inside the SDK's dispatch tasks. A pending host
/// request parks a oneshot here; `respond`/`respond_user_input` resolve it
/// directly, keeping the answer path off the command channel entirely.
#[derive(Default)]
struct Shared {
    options: Option<SessionOptions>,
    /// The evaluation backend answering `Auto`-mode permission requests,
    /// snapshotted at session start.
    eval: Option<Arc<waku_protocol::eval::EvalSettings>>,
    /// The live session's id, captured at connect — headless teardown needs
    /// it to remove the session-state directory.
    session_id: Option<String>,
    permissions: HashMap<String, oneshot::Sender<String>>,
    user_inputs: HashMap<String, oneshot::Sender<Vec<UserInputAnswer>>>,
}

pub struct CopilotDriver {
    commands: UnboundedSender<CommandMessage>,
    shared: Arc<Mutex<Shared>>,
    announced_agent_surface: bool,
    computer_use: Option<super::computer_use::ComputerUseRuntime>,
}

struct CopilotRun {
    binary: std::path::PathBuf,
    cwd: std::path::PathBuf,
    model: Option<String>,
    reasoning_effort: Option<String>,
    context_window: Option<String>,
    agent_preset: Option<String>,
    agent: Option<crate::agent::AgentLaunchEnv>,
    subagents: Option<waku_protocol::model::SubagentSpec>,
    resume_session_id: Option<String>,
    events: DriverEventSender,
    shared: Arc<Mutex<Shared>>,
    commands: UnboundedReceiver<CommandMessage>,
    computer_use_config: Option<super::computer_use::ComputerUseConfig>,
    mcp_servers: Vec<(String, McpServerConfig)>,
}

fn computer_use_hint(config: &super::computer_use::ComputerUseConfig) -> String {
    super::computer_use::hint(&config.skill_path)
}

fn copilot_mcp_servers(servers: &[super::McpServerSpec]) -> Vec<(String, McpServerConfig)> {
    servers
        .iter()
        .filter_map(|server| {
            if let Some((name, command, args, env)) = server.stdio_parts() {
                return Some((
                    name.to_owned(),
                    McpServerConfig::Stdio(McpStdioServerConfig {
                        command: command.display().to_string(),
                        args: args.to_vec(),
                        env: env.clone().into_iter().collect(),
                        ..Default::default()
                    }),
                ));
            }
            server.http_parts().map(|(name, url, token)| {
                (
                    name.to_owned(),
                    McpServerConfig::Http(McpHttpServerConfig {
                        url: url.to_owned(),
                        headers: [("Authorization".into(), format!("Bearer {token}"))].into(),
                        ..Default::default()
                    }),
                )
            })
        })
        .collect()
}

impl CopilotDriver {
    pub fn start(options: DriverStartOptions, events: DriverEventSender) -> anyhow::Result<Self> {
        let DriverStartOptions {
            binary,
            cwd,
            mode,
            model,
            reasoning_effort,
            service_tier,
            context_window,
            agent_preset,
            computer_use_enabled,
            computer_use_runtime,
            agent,
            read_own_transcript: _,
            subagents,
            mcp_servers,
            http_mcp_capability_recorder: _,
            provider_cursor,
            eval,
            sandbox: _,
            allow_model_fallback: _,
            ephemeral: _,
        } = options;
        let resume_session_id = match provider_cursor {
            Some(ProviderResumeCursor::Copilot { session_id }) => Some(session_id),
            Some(cursor) => {
                return Err(anyhow!(
                    "cannot resume GitHub Copilot from a {} cursor",
                    cursor.provider().display_name()
                ));
            }
            None => None,
        };
        let shared = Arc::new(Mutex::new(Shared {
            options: Some(SessionOptions {
                mode,
                model: model.clone(),
                reasoning_effort: reasoning_effort.clone(),
                service_tier,
                context_window: context_window.clone(),
            }),
            eval: eval.map(Arc::new),
            ..Default::default()
        }));
        // `session.create`'s system message is this provider's announcement
        // channel; a resumed session keeps the message it was created with,
        // so it reports `Silent` and hears about the surface through
        // first-prompt context instead.
        let announced_agent_surface = agent.is_some() && resume_session_id.is_none();
        let computer_use = super::computer_use::ComputerUseRuntime::for_launch(
            computer_use_enabled,
            computer_use_runtime,
            events.clone(),
        )?;

        let computer_use_config = computer_use.as_ref().map(|runtime| runtime.config.clone());
        let mcp_servers = copilot_mcp_servers(&mcp_servers);
        // `UnboundedSender::send` is synchronous, so the `DriverControl`
        // methods talk straight into the runtime task — no pump thread.
        let (commands, command_rx) = tokio::sync::mpsc::unbounded_channel();
        let thread_events = events.clone();
        let thread_shared = shared.clone();
        thread::Builder::new()
            .name("waku-copilot".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = thread_events
                            .send(DriverEvent::Error(format!("GitHub Copilot: {error}")));
                        let _ = thread_events.send(DriverEvent::ProcessExited);
                        return;
                    }
                };
                runtime.block_on(run(CopilotRun {
                    binary,
                    cwd,
                    model,
                    reasoning_effort,
                    context_window,
                    agent_preset,
                    agent,
                    subagents,
                    resume_session_id,
                    events: thread_events.clone(),
                    shared: thread_shared,
                    commands: command_rx,
                    computer_use_config,
                    mcp_servers,
                }));
                let _ = thread_events.send(DriverEvent::ProcessExited);
            })
            .context("failed to start the GitHub Copilot runtime")?;

        Ok(Self {
            commands,
            shared,
            announced_agent_surface,
            computer_use,
        })
    }
}

async fn run(launch: CopilotRun) {
    let events = launch.events.clone();
    if let Err(error) = run_inner(launch).await {
        let _ = events.send(DriverEvent::Error(format!("GitHub Copilot: {error}")));
    }
}

async fn run_inner(launch: CopilotRun) -> anyhow::Result<()> {
    let CopilotRun {
        binary,
        cwd,
        model,
        reasoning_effort,
        context_window,
        agent_preset,
        agent,
        subagents,
        resume_session_id,
        events,
        shared,
        mut commands,
        computer_use_config,
        mcp_servers,
    } = launch;

    let mut client_options = ClientOptions::default();
    client_options.program = CliProgram::Path(binary.clone());
    client_options.working_directory = cwd.clone();
    client_options.env = crate::command_env::spawn_environment(&binary, agent.as_ref());
    client_options.client_info = Some(
        ClientInfo::new()
            .with_application_name(crate::identity::APP_NAME)
            .with_application_version(env!("CARGO_PKG_VERSION")),
    );
    let client = match Client::start(client_options).await {
        Ok(client) => client,
        Err(error) => {
            let _ = events.send(DriverEvent::Error(format!("GitHub Copilot: {error}")));
            return Ok(());
        }
    };

    let handler = Arc::new(CopilotHandler {
        events: events.clone(),
        shared: shared.clone(),
    });
    let session = match resume_session_id {
        Some(session_id) => {
            let mut resume = ResumeSessionConfig::new(SessionId::new(session_id))
                .with_working_directory(&cwd)
                .with_client_name(crate::identity::APP_NAME)
                .with_permission_handler(handler.clone())
                .with_user_input_handler(handler.clone())
                .with_exit_plan_mode_handler(handler)
                .with_include_sub_agent_streaming_events(true);
            resume.streaming = Some(true);
            resume.model = model;
            resume.reasoning_effort = reasoning_effort;
            resume.context_tier = context_window;
            resume.agent = agent_preset;
            if let Some(agents) = subagents
                .as_ref()
                .and_then(crate::subagents::copilot_custom_agents)
            {
                resume = resume.with_custom_agents(agents);
            }
            if !mcp_servers.is_empty() {
                resume.mcp_servers = Some(mcp_servers.clone().into_iter().collect());
            }
            if let Some(computer_use) = &computer_use_config {
                resume.skill_directories = Some(vec![
                    computer_use
                        .skill_path
                        .parent()
                        .expect("bundled skill has a directory")
                        .to_path_buf(),
                ]);
                resume.system_message = Some(
                    SystemMessageConfig::new()
                        .with_mode("append")
                        .with_content(computer_use_hint(computer_use)),
                );
            }
            client.resume_session(resume).await
        }
        None => {
            let mut config = SessionConfig::default()
                .with_working_directory(&cwd)
                .with_client_name(crate::identity::APP_NAME)
                .with_permission_handler(handler.clone())
                .with_user_input_handler(handler.clone())
                .with_exit_plan_mode_handler(handler)
                .with_include_sub_agent_streaming_events(true);
            config.streaming = Some(true);
            config.model = model;
            config.reasoning_effort = reasoning_effort;
            config.context_tier = context_window;
            config.agent = agent_preset;
            if let Some(agents) = subagents
                .as_ref()
                .and_then(crate::subagents::copilot_custom_agents)
            {
                config = config.with_custom_agents(agents);
            }
            if !mcp_servers.is_empty() {
                config.mcp_servers = Some(mcp_servers.into_iter().collect());
            }
            if let Some(computer_use) = &computer_use_config {
                config.skill_directories = Some(vec![
                    computer_use
                        .skill_path
                        .parent()
                        .expect("bundled skill has a directory")
                        .to_path_buf(),
                ]);
            }
            // `goddard-agent` is on PATH but nothing else tells the model it
            // exists — the system-message append is this provider's
            // announcement channel.
            let mut instructions = Vec::new();
            if let Some(agent) = &agent {
                instructions.push(crate::agent::surface_instruction(
                    "goddard-agent",
                    &agent.scope(),
                ));
            }
            if let Some(computer_use) = &computer_use_config {
                instructions.push(computer_use_hint(computer_use));
            }
            if !instructions.is_empty() {
                config.system_message = Some(
                    SystemMessageConfig::new()
                        .with_mode("append")
                        .with_content(instructions.join("\n\n")),
                );
            }
            client.create_session(config).await
        }
    };
    let session = match session {
        Ok(session) => session,
        Err(error) => {
            let _ = events.send(DriverEvent::Error(format!("GitHub Copilot: {error}")));
            let _ = client.stop().await;
            return Ok(());
        }
    };
    let session_id = session.id().as_str().to_owned();
    shared.lock().session_id = Some(session_id.clone());
    let _ = events.send(DriverEvent::Connected {
        provider_cursor: Some(ProviderResumeCursor::Copilot { session_id }),
    });

    let mut stream = CopilotStream::default();
    let mut events_rx = session.subscribe();
    // One select loop serves the command channel and the event subscription.
    // The SDK dispatches handler callbacks on sibling runtime tasks, so a
    // parked permission prompt never stalls the command that answers it.
    loop {
        tokio::select! {
            command = commands.recv() => {
                let Some(command) = command else { break };
                match command {
                    CommandMessage::Prompt { text, attachments } => {
                        let mut message = MessageOptions::new(text);
                        let attachments = copilot_attachments(attachments);
                        if !attachments.is_empty() {
                            message = message.with_attachments(attachments);
                        }
                        if let Err(error) = session.send(message).await {
                            let _ = events.send(DriverEvent::Error(format!(
                                "GitHub Copilot: {error}"
                            )));
                        }
                    }
                    CommandMessage::Steer { text, attachments } => {
                        // Immediate delivery is the SDK's steering lane: the
                        // CLI folds the message into the in-flight run at the
                        // next model call — its `user.message` echo reports
                        // `delivery: "steering"` — while the default enqueue
                        // mode would queue a second turn of its own.
                        if !stream.turn_open {
                            let _ = events.send(DriverEvent::steer_rejected_keyed(
                                text,
                                localized!("errors.provider_no_active_turn",
                                    provider = "GitHub Copilot"),
                            ));
                            continue;
                        }
                        let mut message =
                            MessageOptions::new(text.clone()).with_mode(DeliveryMode::Immediate);
                        if !attachments.is_empty() {
                            message = message.with_attachments(copilot_attachments(attachments));
                        }
                        match session.send(message).await {
                            Ok(_) => {
                                let _ = events.send(DriverEvent::SteerAccepted {
                                    submission_id: None,
                                    message: text,
                                    sent_by_task: None,
                                    hidden: false,
                                    report_trigger: None,
                                });
                            }
                            Err(error) => {
                                let _ = events.send(DriverEvent::steer_rejected_keyed(
                                    text,
                                    localized!("errors.provider_transport_write",
                                        provider = "GitHub Copilot", error = error),
                                ));
                            }
                        }
                    }
                    CommandMessage::Cancel => {
                        if let Err(error) = session.abort().await {
                            let _ = events.send(DriverEvent::Error(format!(
                                "GitHub Copilot: {error}"
                            )));
                        }
                    }
                    CommandMessage::ApplyOptions { options, reply } => {
                        let model = options.model.as_deref().expect("validated model update");
                        let request = ModelSwitchToRequest {
                            model_id: model.to_owned(),
                            reasoning_effort: options.reasoning_effort.clone(),
                            context_tier: options.context_window.as_deref().map(context_tier),
                            require_available: Some(true),
                            ..Default::default()
                        };
                        // The convenience set_model API discards deferred and
                        // confirmation_required outcomes. Inspect the original
                        // reply before allowing a prompt under these settings.
                        let applied = match tokio::time::timeout(OPTIONS_TIMEOUT, async {
                            session.rpc().model().switch_to(request).await
                        }).await {
                            Ok(Ok(result)) if result.deferred != Some(true)
                                && result.confirmation.is_none()
                                && result.status.as_deref().is_none_or(|status|
                                    matches!(status, "completed" | "applied" | "unchanged"))
                                && (result.model_id.as_deref() == Some(model)
                                    || (model == "auto" && result.model_id.is_some())) => Ok(()),
                            Ok(Ok(_)) => Err(anyhow!("the selected model settings are deferred or unconfirmed")),
                            Ok(Err(error)) => Err(anyhow::Error::new(error)),
                            Err(_) => Err(anyhow!("model settings were not confirmed within 30 seconds")),
                        };
                        if let Err(error) = applied {
                            let _ = reply.send(false);
                            let _ = events.send(DriverEvent::Error(format!(
                                "GitHub Copilot: {error}"
                            )));
                            break;
                        }
                        shared.lock().options = Some(options);
                        let _ = reply.send(true);
                    }
                    CommandMessage::Shutdown => break,
                }
            }
            event = events_rx.recv() => {
                match event {
                    Ok(event) => handle_event(&event, &events, &mut stream),
                    Err(error)
                        if matches!(
                            error.kind(),
                            github_copilot_sdk::subscription::RecvErrorKind::Lagged(_)
                        ) =>
                    {
                        // A lagged subscriber loses transient deltas only —
                        // persisted state is recoverable through `get_events`.
                        continue;
                    }
                    Err(_) => break,
                }
            }
        }
    }

    let _ = session.disconnect().await;
    let _ = client.stop().await;
    Ok(())
}

#[derive(Default)]
struct CopilotStream {
    /// The session settles turns through `session.idle`; `assistant.turn_start`
    /// opens one here so a late idle cannot fabricate a finish.
    turn_open: bool,
    /// `assistant.message_delta` already streamed these message ids — the
    /// settled `assistant.message` must not re-emit their full content.
    streamed_messages: HashSet<String>,
    /// Tool-call start data kept so a completion can reuse its title.
    tools: HashMap<String, (ActivityKind, String)>,
    /// Copilot gives every subagent event an agent id. Keep the item between
    /// lifecycle edges so completion/failure preserves its role, parent, and
    /// original start time.
    subagents: HashMap<String, BackgroundWorkItem>,
}

fn subagent_work_id(event: &SessionEvent, tool_call_id: &str) -> String {
    event
        .agent_id
        .clone()
        .unwrap_or_else(|| tool_call_id.to_owned())
}

fn subagent_title(display_name: &str, agent_name: &str) -> String {
    [display_name, agent_name]
        .into_iter()
        .map(str::trim)
        .find(|name| !name.is_empty())
        .unwrap_or("Subagent")
        .to_owned()
}

fn handle_subagent_event(
    event: &SessionEvent,
    events: &impl DriverEventSink,
    stream: &mut CopilotStream,
) -> bool {
    match event.parsed_type() {
        SessionEventType::SubagentStarted => {
            let Some(data) = event.typed_data::<SubagentStartedData>() else {
                return true;
            };
            let id = subagent_work_id(event, &data.tool_call_id);
            let mut work = BackgroundWorkItem::new(
                BackgroundWorkKind::Subagent,
                id.clone(),
                subagent_title(&data.agent_display_name, &data.agent_name),
                BackgroundWorkStatus::Running,
            );
            work.detail =
                (!data.agent_description.trim().is_empty()).then(|| data.agent_description.clone());
            work.background = data
                .execution_mode
                .as_deref()
                .is_some_and(|mode| mode.eq_ignore_ascii_case("background"));
            work.origin_activity_id = Some(data.tool_call_id.clone());
            work.role = Some(data.agent_name.clone());
            work.model = data.model.clone();
            work.parent_id = data.parent_id.clone();
            stream.subagents.insert(id, work.clone());
            let _ = events.send(DriverEvent::BackgroundWork(BackgroundWorkEvent::Upsert(
                work,
            )));
        }
        SessionEventType::SubagentConfigured => {
            let Some(agent_id) = event.agent_id.as_deref() else {
                return true;
            };
            let Some(data) = event.typed_data::<SubagentConfiguredData>() else {
                return true;
            };
            let work = stream.subagents.get_mut(agent_id).map(|work| {
                work.model = Some(data.model.clone());
                work.detail = data
                    .reasoning_effort
                    .as_ref()
                    .map(|effort| format!("Reasoning effort: {effort}"));
                work.updated_at_ms = waku_protocol::model::unix_time_millis();
                work.clone()
            });
            if let Some(work) = work {
                let _ = events.send(DriverEvent::BackgroundWork(BackgroundWorkEvent::Upsert(
                    work,
                )));
            }
        }
        SessionEventType::SubagentCompleted => {
            let Some(data) = event.typed_data::<SubagentCompletedData>() else {
                return true;
            };
            let id = subagent_work_id(event, &data.tool_call_id);
            let mut work = stream.subagents.remove(&id).unwrap_or_else(|| {
                let mut work = BackgroundWorkItem::new(
                    BackgroundWorkKind::Subagent,
                    id.clone(),
                    subagent_title(&data.agent_display_name, &data.agent_name),
                    BackgroundWorkStatus::Completed,
                );
                work.origin_activity_id = Some(data.tool_call_id.clone());
                work.role = Some(data.agent_name.clone());
                work
            });
            work.status = if data.cancelled == Some(true) {
                BackgroundWorkStatus::Stopped
            } else {
                BackgroundWorkStatus::Completed
            };
            work.model = data.model.clone().or(work.model);
            work.duration_ms = data
                .duration_ms
                .and_then(|duration| u64::try_from(duration).ok());
            work.updated_at_ms = waku_protocol::model::unix_time_millis();
            let _ = events.send(DriverEvent::BackgroundWork(BackgroundWorkEvent::Upsert(
                work,
            )));
        }
        SessionEventType::SubagentFailed => {
            let Some(data) = event.typed_data::<SubagentFailedData>() else {
                return true;
            };
            let id = subagent_work_id(event, &data.tool_call_id);
            let mut work = stream.subagents.remove(&id).unwrap_or_else(|| {
                let mut work = BackgroundWorkItem::new(
                    BackgroundWorkKind::Subagent,
                    id.clone(),
                    subagent_title(&data.agent_display_name, &data.agent_name),
                    BackgroundWorkStatus::Failed,
                );
                work.origin_activity_id = Some(data.tool_call_id.clone());
                work.role = Some(data.agent_name.clone());
                work
            });
            work.status = BackgroundWorkStatus::Failed;
            work.detail = Some(data.error.clone());
            work.model = data.model.clone().or(work.model);
            work.duration_ms = data
                .duration_ms
                .and_then(|duration| u64::try_from(duration).ok());
            work.updated_at_ms = waku_protocol::model::unix_time_millis();
            let _ = events.send(DriverEvent::BackgroundWork(BackgroundWorkEvent::Upsert(
                work,
            )));
        }
        _ => return false,
    }
    true
}

fn handle_event(event: &SessionEvent, events: &impl DriverEventSink, stream: &mut CopilotStream) {
    if handle_subagent_event(event, events, stream) {
        return;
    }
    // Sub-agent events carry `agent_id`; only the root agent's text and tool
    // activities belong in the main transcript. Their lifecycle is rendered
    // on the background-work surface above, so helper output cannot leak into
    // the root conversation.
    let root_agent = event.agent_id.is_none();
    if !root_agent {
        return;
    }
    match event.parsed_type() {
        SessionEventType::AssistantTurnStart => {
            stream.turn_open = true;
            let _ = events.send(DriverEvent::TurnStarted);
        }
        SessionEventType::AssistantMessageDelta if root_agent => {
            if let Some(data) = event.typed_data::<AssistantMessageDeltaData>() {
                stream.streamed_messages.insert(data.message_id.clone());
                if !data.delta_content.is_empty() {
                    let _ = events.send(DriverEvent::TextDelta(data.delta_content));
                }
            }
        }
        SessionEventType::AssistantMessage if root_agent => {
            if let Some(data) = event.typed_data::<AssistantMessageData>()
                && !data.content.is_empty()
                && !stream.streamed_messages.contains(&data.message_id)
            {
                // Streaming was off or the provider sent no deltas — the final
                // message is the only place the text exists.
                let _ = events.send(DriverEvent::TextDelta(data.content));
            }
        }
        SessionEventType::AssistantReasoningDelta if root_agent => {
            if let Some(data) = event.typed_data::<AssistantReasoningDeltaData>()
                && !data.delta_content.is_empty()
            {
                let _ = events.send(DriverEvent::ReasoningDelta(data.delta_content));
            }
        }
        SessionEventType::ToolExecutionStart => {
            if let Some(data) = event.typed_data::<ToolExecutionStartData>() {
                let kind = ActivityKind::from_tool_name(&data.tool_name);
                let title = tool_title(&data.tool_name, data.arguments.as_ref());
                stream
                    .tools
                    .insert(data.tool_call_id.clone(), (kind, title.clone()));
                let _ = events.send(DriverEvent::RichActivity(
                    activity::tool_activity(
                        Some(data.tool_call_id),
                        kind,
                        title,
                        data.arguments.as_ref(),
                        None,
                        None,
                        false,
                        false,
                    )
                    .with_tool_name(Some(&data.tool_name)),
                ));
            }
        }
        SessionEventType::ToolExecutionComplete => {
            if let Some(data) = event.typed_data::<ToolExecutionCompleteData>() {
                let (kind, title) = stream
                    .tools
                    .remove(&data.tool_call_id)
                    .unwrap_or((ActivityKind::Tool, tr!("activity.tool")));
                let output = data
                    .result
                    .as_ref()
                    .and_then(|result| serde_json::to_value(result).ok())
                    .or_else(|| {
                        data.error
                            .as_ref()
                            .and_then(|error| serde_json::to_value(error).ok())
                    });
                let item = activity::tool_activity(
                    Some(data.tool_call_id),
                    kind,
                    title,
                    None,
                    output.as_ref(),
                    output.as_ref(),
                    !data.success,
                    true,
                );
                let _ = events.send(DriverEvent::RichActivity(item));
            }
        }
        SessionEventType::SessionIdle => {
            let aborted = event
                .typed_data::<SessionIdleData>()
                .and_then(|data| data.aborted)
                .unwrap_or(false);
            if std::mem::take(&mut stream.turn_open) {
                let _ = events.send(DriverEvent::TurnFinished {
                    success: !aborted,
                    summary: None,
                    summary_i18n: None,
                });
            }
        }
        SessionEventType::SessionTitleChanged => {
            if let Some(data) = event.typed_data::<SessionTitleChangedData>() {
                let _ = events.send(DriverEvent::AutoTitleUpdated(Some(data.title)));
            }
        }
        SessionEventType::SessionUsageInfo => {
            if let Some(data) = event.typed_data::<SessionUsageInfoData>() {
                let _ = events.send(DriverEvent::UsageUpdated {
                    context_tokens: u64::try_from(data.current_tokens).ok(),
                    context_window: u64::try_from(data.token_limit).ok(),
                });
            }
        }
        SessionEventType::SessionError => {
            // Transient `model_call` errors retry inside the CLI's agent loop;
            // surfacing them would flash the UI for a recoverable condition.
            if event.is_transient_error() {
                return;
            }
            let message = event
                .data
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown error")
                .to_owned();
            let _ = events.send(DriverEvent::Error(message.clone()));
            if std::mem::take(&mut stream.turn_open) {
                let _ = events.send(DriverEvent::TurnFinished {
                    success: false,
                    summary: Some(message),
                    summary_i18n: None,
                });
            }
        }
        _ => {}
    }
}

/// The permission request's most specific human-readable target — command,
/// path, or URL — falling back to the generic tool prompt.
fn permission_title(
    data: &PermissionRequestData,
) -> (String, Option<waku_protocol::WireTranslation>) {
    for key in [
        "command",
        "fileName",
        "path",
        "url",
        "toolName",
        "serverName",
        "tool",
    ] {
        if let Some(value) = permission_string(data, key) {
            return (value, None);
        }
    }
    let pair = localized!("permission.run_a_tool");
    (pair.0, Some(pair.1))
}

fn permission_detail(
    data: &PermissionRequestData,
) -> (String, Option<waku_protocol::WireTranslation>) {
    if let Some(detail) = permission_string(data, "description") {
        return (detail, None);
    }
    let pair = localized!("permission.agent_asks_for_permission");
    (pair.0, Some(pair.1))
}

/// The objects a permission field may live in, outermost first. The CLI sends
/// the request nested under `permissionRequest`; the SDK copies the whole
/// event into `extra`, so that is where the fields actually are.
fn permission_containers(data: &PermissionRequestData) -> impl Iterator<Item = &Value> {
    std::iter::once(&data.extra)
        .chain(data.extra.get("permissionRequest"))
        .chain(data.extra.get("request"))
}

fn permission_string(data: &PermissionRequestData, key: &str) -> Option<String> {
    permission_containers(data)
        .find_map(|container| container.get(key).and_then(Value::as_str))
        .map(str::to_owned)
}

/// The CLI's session-scoped approval, which remembers a command, path class,
/// or domain for the rest of the session. Kinds it cannot express decline the
/// option entirely rather than silently degrading to approve-once.
fn permission_for_session(data: &PermissionRequestData) -> Option<PermissionDecision> {
    let approval = match data.kind? {
        PermissionRequestKind::Read => PermissionDecisionApproveForSessionApproval::Read(
            PermissionDecisionApproveForSessionApprovalRead::default(),
        ),
        PermissionRequestKind::Write => PermissionDecisionApproveForSessionApproval::Write(
            PermissionDecisionApproveForSessionApprovalWrite::default(),
        ),
        PermissionRequestKind::Shell => {
            let identifier = permission_string(data, "commandIdentifier")
                .or_else(|| permission_string(data, "command_identifier"))?;
            PermissionDecisionApproveForSessionApproval::Commands(
                PermissionDecisionApproveForSessionApprovalCommands {
                    command_identifiers: vec![identifier],
                    ..Default::default()
                },
            )
        }
        PermissionRequestKind::Url => {
            let url = permission_string(data, "url")?;
            let domain = url
                .split_once("://")
                .map_or(url.as_str(), |(_, value)| value)
                .split(['/', '?', '#'])
                .next()
                .and_then(|authority| authority.rsplit('@').next())
                .and_then(|host| host.split(':').next())
                .filter(|host| !host.is_empty())
                .map(|host| host.to_ascii_lowercase())?;
            return Some(PermissionDecision::ApproveForSession(
                PermissionDecisionApproveForSession {
                    approval: None,
                    domain: Some(domain),
                    ..Default::default()
                },
            ));
        }
        _ => return None,
    };
    Some(PermissionDecision::ApproveForSession(
        PermissionDecisionApproveForSession {
            approval: Some(approval),
            domain: None,
            ..Default::default()
        },
    ))
}

fn tool_title(tool_name: &str, arguments: Option<&Value>) -> String {
    activity::input_title(arguments)
        .or_else(|| {
            let arguments = arguments?;
            for key in ["command", "description", "path", "fileName", "url", "query"] {
                if let Some(value) = arguments.get(key).and_then(Value::as_str) {
                    let value = value.trim();
                    if !value.is_empty() {
                        return Some(value.to_owned());
                    }
                }
            }
            None
        })
        .unwrap_or_else(|| tool_name.to_owned())
}

fn context_tier(window: &str) -> ContextTier {
    match window.trim().to_ascii_lowercase().as_str() {
        "long_context" | "1m" | "long" => ContextTier::LongContext,
        "default" => ContextTier::Default,
        _ => ContextTier::Unknown,
    }
}

/// The SDK-dispatched callbacks for the session. Every handler parks on a
/// oneshot the `DriverControl` side resolves, so the UI's answer path is the
/// same `respond`/`respond_user_input` every other provider uses.
struct CopilotHandler {
    events: DriverEventSender,
    shared: Arc<Mutex<Shared>>,
}

#[async_trait]
impl PermissionHandler for CopilotHandler {
    async fn handle(
        &self,
        _session_id: SessionId,
        request_id: RequestId,
        data: PermissionRequestData,
    ) -> PermissionResult {
        if data.managed_settings_enabled {
            return PermissionResult::user_not_available();
        }
        if matches!(data.kind, Some(PermissionRequestKind::Shell))
            && permission_string(&data, "command")
                .as_deref()
                .is_some_and(crate::agent_readonly::readonly_agent_command)
        {
            return PermissionResult::approve_once();
        }
        let (mode, eval) = {
            let shared = self.shared.lock();
            (
                shared
                    .options
                    .as_ref()
                    .map(|options| options.mode)
                    .unwrap_or(RuntimeMode::Ask),
                shared.eval.clone(),
            )
        };
        // `Auto` never answers blindly: the review replies when a backend is
        // configured and the user does when it is not.
        let interactive = mode == RuntimeMode::Ask
            || (mode == RuntimeMode::Auto && eval.is_none())
            || data.managed_approval_required == Some(true);
        if !interactive {
            match (mode, eval) {
                (RuntimeMode::Auto, Some(eval)) => {
                    let action = crate::permission_review::PendingAction {
                        provider: "copilot",
                        tool: permission_string(&data, "toolName")
                            .or_else(|| permission_string(&data, "tool"))
                            .unwrap_or_else(|| format!("{:?}", data.kind)),
                        arguments: data.extra.to_string(),
                        call_id: request_id.to_string(),
                        detail: permission_string(&data, "description"),
                    };
                    let verdict = tokio::task::spawn_blocking(move || {
                        crate::permission_review::review_action(&eval, &action)
                    })
                    .await
                    .unwrap_or(crate::permission_review::ReviewVerdict::Escalate);
                    if verdict == crate::permission_review::ReviewVerdict::Allow {
                        return PermissionResult::approve_once();
                    }
                }
                _ => return PermissionResult::approve_once(),
            }
        }

        let key = request_id.to_string();
        let (sender, receiver) = oneshot::channel();
        self.shared.lock().permissions.insert(key.clone(), sender);
        let mut options = vec![PermissionOption::keyed(
            "allow",
            localized!("permission.allow_once"),
            true,
        )];
        if permission_for_session(&data).is_some() {
            options.push(PermissionOption::keyed(
                "allowSession",
                localized!("permission.allow_for_session"),
                true,
            ));
        }
        options.push(PermissionOption::keyed(
            "deny",
            localized!("common.deny"),
            false,
        ));
        let (title, title_i18n) = permission_title(&data);
        let (detail, detail_i18n) = permission_detail(&data);
        let _ = self.events.send(DriverEvent::Permission {
            request_id: key,
            title,
            title_i18n,
            detail,
            detail_i18n,
            options,
        });
        match receiver.await {
            Ok(option_id) => match option_id.as_str() {
                "allow" => PermissionResult::approve_once(),
                "allowSession" => permission_for_session(&data)
                    .map(PermissionResult::from)
                    .unwrap_or_else(PermissionResult::approve_once),
                _ => PermissionResult::reject(None),
            },
            // The driver went away mid-request; abstain so another attached
            // client could still answer, though there normally is none.
            Err(_) => PermissionResult::no_result(),
        }
    }
}

#[async_trait]
impl UserInputHandler for CopilotHandler {
    async fn handle(
        &self,
        _session_id: SessionId,
        question: String,
        choices: Option<Vec<String>>,
        _allow_freeform: Option<bool>,
    ) -> Option<UserInputResponse> {
        let request_id = uuid::Uuid::new_v4().to_string();
        let options: Vec<UserInputOption> = choices
            .unwrap_or_default()
            .into_iter()
            .map(|label| UserInputOption {
                label,
                description: None,
            })
            .collect();
        let (sender, receiver) = oneshot::channel();
        self.shared
            .lock()
            .user_inputs
            .insert(request_id.clone(), sender);
        let _ = self.events.send(DriverEvent::UserInputRequested {
            request_id,
            questions: vec![UserInputQuestion {
                id: "answer".to_owned(),
                header: "Question".to_owned(),
                question,
                options,
                multi_select: false,
            }],
        });
        let answers = receiver.await.ok()?;
        let answer = answers
            .iter()
            .find(|answer| answer.question_id == "answer")
            .or_else(|| answers.first())?
            .answers
            .first()?
            .clone();
        Some(UserInputResponse {
            answer,
            was_freeform: true,
        })
    }
}

#[async_trait]
impl ExitPlanModeHandler for CopilotHandler {
    async fn handle(&self, _session_id: SessionId, data: ExitPlanModeData) -> ExitPlanModeResult {
        let request_id = uuid::Uuid::new_v4().to_string();
        let (sender, receiver) = oneshot::channel();
        self.shared
            .lock()
            .permissions
            .insert(request_id.clone(), sender);
        let (title, title_i18n) = localized!("permission.exit_plan_mode");
        let _ = self.events.send(DriverEvent::Permission {
            request_id,
            title,
            title_i18n: Some(title_i18n),
            detail: data.summary,
            options: vec![
                PermissionOption::keyed("allow", localized!("permission.allow_once"), true),
                PermissionOption::keyed("deny", localized!("common.deny"), false),
            ],
            detail_i18n: None,
        });
        match receiver.await {
            Ok(option_id) => ExitPlanModeResult {
                approved: option_id == "allow",
                selected_action: None,
                feedback: None,
            },
            Err(_) => ExitPlanModeResult {
                approved: false,
                selected_action: None,
                feedback: None,
            },
        }
    }
}

/// Composer chips map onto the SDK's typed attachments: directories attach
/// as `Directory`, everything else — including images — as a `File` path the
/// CLI reads itself. The merged `@`-mention text stays in the prompt, the
/// same shape the CLI produces for its own mentions.
fn copilot_attachments(attachments: Vec<MessageAttachment>) -> Vec<Attachment> {
    attachments
        .into_iter()
        .map(|attachment| {
            if attachment.is_dir {
                Attachment::Directory {
                    path: attachment.path,
                    display_name: Some(attachment.name),
                }
            } else {
                Attachment::File {
                    path: attachment.path,
                    display_name: Some(attachment.name),
                    line_range: None,
                }
            }
        })
        .collect()
}

impl DriverControl for CopilotDriver {
    fn begin_shutdown(&self) {
        if let Some(runtime) = &self.computer_use {
            runtime.begin_shutdown();
        }
    }

    fn prompt(&self, prompt: String) {
        let _ = self.commands.send(CommandMessage::Prompt {
            text: prompt,
            attachments: Vec::new(),
        });
    }

    fn prompt_with_attachments(&self, prompt: String, attachments: Vec<MessageAttachment>) {
        let _ = self.commands.send(CommandMessage::Prompt {
            text: prompt,
            attachments,
        });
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
        self.steer_with_attachments(prompt, Vec::new());
    }

    fn supports_attachment_steer(&self, attachments: &[MessageAttachment]) -> bool {
        attachments.iter().all(|file| file.session_id.is_none())
    }

    fn steer_with_attachments(&self, prompt: String, attachments: Vec<MessageAttachment>) {
        let _ = self.commands.send(CommandMessage::Steer {
            text: prompt,
            attachments,
        });
    }

    fn cancel(&self) {
        let _ = self.commands.send(CommandMessage::Cancel);
    }

    fn cancel_computer_use(&self) {
        if let Some(computer_use) = &self.computer_use {
            computer_use.stop();
        }
    }

    fn computer_use_available(&self) -> bool {
        self.computer_use.is_some()
    }

    fn respond(&self, request_id: String, option_id: String) {
        if let Some(sender) = self.shared.lock().permissions.remove(&request_id) {
            let _ = sender.send(option_id);
        }
    }

    fn respond_user_input(&self, request_id: String, answers: Vec<UserInputAnswer>) {
        if let Some(sender) = self.shared.lock().user_inputs.remove(&request_id) {
            let _ = sender.send(answers);
        }
    }

    fn apply_options(&self, options: SessionOptions) -> bool {
        let previous = self.shared.lock().options.clone();
        if previous.as_ref() == Some(&options) {
            return true;
        }
        // Mode lives in our own permission handler, so it always absorbs.
        // Model carries effort and context tier through `session.set_model` —
        // with no explicit model there is nothing to retarget, so those
        // changes ask for a restart instead.
        let modelled_change = previous.as_ref().is_none_or(|previous| {
            previous.model != options.model
                || previous.reasoning_effort != options.reasoning_effort
                || previous.service_tier != options.service_tier
                || previous.context_window != options.context_window
        });
        if !modelled_change {
            self.shared.lock().options = Some(options);
            return true;
        }
        if options.model.is_none() {
            return false;
        }
        let (reply, response) = crossbeam_channel::bounded(1);
        if self
            .commands
            .send(CommandMessage::ApplyOptions { options, reply })
            .is_err()
        {
            return false;
        }
        match response
            .recv_timeout(OPTIONS_TIMEOUT.saturating_add(std::time::Duration::from_secs(5)))
        {
            Ok(applied) => applied,
            Err(_) => {
                self.begin_shutdown();
                false
            }
        }
    }

    fn delete_provider_session(&self) {
        let Some(session_id) = self.shared.lock().session_id.clone() else {
            return;
        };
        // The CLI persists every session under session-state/<id>/; dropping
        // the directory is the delete — a still-running session simply keeps
        // writing to unlinked paths.
        if let Err(error) = crate::copilot_session::delete_session(&session_id) {
            eprintln!("GitHub Copilot session delete failed: {error:#}");
        }
    }

    fn rollback(&self, _turns: usize) -> anyhow::Result<Option<ProviderResumeCursor>> {
        Err(anyhow!(
            "conversation rollback is not supported by this provider transport"
        ))
    }
}

impl Drop for CopilotDriver {
    fn drop(&mut self) {
        self.begin_shutdown();
        let _ = self.commands.send(CommandMessage::Shutdown);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn copilot_event(event_type: &str, agent_id: Option<&str>, data: Value) -> SessionEvent {
        SessionEvent {
            id: uuid::Uuid::new_v4().to_string(),
            timestamp: "2026-01-01T00:00:00Z".to_owned(),
            parent_id: None,
            ephemeral: None,
            agent_id: agent_id.map(str::to_owned),
            debug_cli_received_at_ms: None,
            debug_ws_forwarded_at_ms: None,
            event_type: event_type.to_owned(),
            data,
        }
    }

    #[test]
    fn copilot_subagent_lifecycle_is_background_work_not_root_transcript() {
        let (events, event_rx) = crate::driver::test_event_channel();
        let mut stream = CopilotStream::default();
        handle_event(
            &copilot_event(
                "subagent.started",
                Some("agent-1"),
                serde_json::json!({
                    "agentDescription": "Searches the codebase",
                    "agentDisplayName": "Goddard Explore",
                    "agentName": "goddard-explore",
                    "agentType": "explorer",
                    "executionMode": "background",
                    "model": "gpt-5-mini",
                    "parentId": "parent-agent",
                    "toolCallId": "call-1"
                }),
            ),
            &events,
            &mut stream,
        );
        // A helper turn marker must not open or settle the foreground turn.
        handle_event(
            &copilot_event(
                "assistant.turn_start",
                Some("agent-1"),
                serde_json::json!({"turnId": "sub-turn"}),
            ),
            &events,
            &mut stream,
        );
        handle_event(
            &copilot_event(
                "subagent.completed",
                Some("agent-1"),
                serde_json::json!({
                    "agentDisplayName": "Goddard Explore",
                    "agentName": "goddard-explore",
                    "cancelled": false,
                    "durationMs": 42,
                    "model": "gpt-5-mini",
                    "toolCallId": "call-1"
                }),
            ),
            &events,
            &mut stream,
        );
        // The root still owns the ordinary turn lifecycle.
        handle_event(
            &copilot_event(
                "assistant.turn_start",
                None,
                serde_json::json!({"turnId": "root-turn"}),
            ),
            &events,
            &mut stream,
        );
        handle_event(
            &copilot_event("session.idle", None, serde_json::json!({"aborted": false})),
            &events,
            &mut stream,
        );

        let seen: Vec<DriverEvent> = event_rx.try_iter().collect();
        let work: Vec<&BackgroundWorkItem> = seen
            .iter()
            .filter_map(|event| match event {
                DriverEvent::BackgroundWork(BackgroundWorkEvent::Upsert(item)) => Some(item),
                _ => None,
            })
            .collect();
        assert_eq!(work.len(), 2);
        assert_eq!(work[0].status, BackgroundWorkStatus::Running);
        assert_eq!(work[0].role.as_deref(), Some("goddard-explore"));
        assert_eq!(work[0].model.as_deref(), Some("gpt-5-mini"));
        assert_eq!(work[0].parent_id.as_deref(), Some("parent-agent"));
        assert!(work[0].background);
        assert_eq!(work[1].status, BackgroundWorkStatus::Completed);
        assert_eq!(work[1].duration_ms, Some(42));
        assert_eq!(
            seen.iter()
                .filter(|event| matches!(event, DriverEvent::TurnStarted))
                .count(),
            1
        );
        assert!(
            seen.iter()
                .any(|event| matches!(event, DriverEvent::TurnFinished { success: true, .. }))
        );
    }

    #[test]
    fn copilot_subagent_failure_preserves_attribution_and_error() {
        let (events, event_rx) = crate::driver::test_event_channel();
        let mut stream = CopilotStream::default();
        handle_event(
            &copilot_event(
                "subagent.started",
                Some("agent-2"),
                serde_json::json!({
                    "agentDescription": "Investigates the issue",
                    "agentDisplayName": "Goddard Heavy",
                    "agentName": "goddard-heavy",
                    "toolCallId": "call-2"
                }),
            ),
            &events,
            &mut stream,
        );
        handle_event(
            &copilot_event(
                "subagent.failed",
                Some("agent-2"),
                serde_json::json!({
                    "agentDisplayName": "Goddard Heavy",
                    "agentName": "goddard-heavy",
                    "durationMs": 7,
                    "error": "model unavailable",
                    "toolCallId": "call-2"
                }),
            ),
            &events,
            &mut stream,
        );

        let work: Vec<BackgroundWorkItem> = event_rx
            .try_iter()
            .filter_map(|event| match event {
                DriverEvent::BackgroundWork(BackgroundWorkEvent::Upsert(item)) => Some(item),
                _ => None,
            })
            .collect();
        assert_eq!(work.len(), 2);
        assert_eq!(work[1].status, BackgroundWorkStatus::Failed);
        assert_eq!(work[1].role.as_deref(), Some("goddard-heavy"));
        assert_eq!(work[1].detail.as_deref(), Some("model unavailable"));
        assert_eq!(work[1].duration_ms, Some(7));
    }

    /// Drives a real agent through the SDK-backed driver. Ignored by default:
    /// it needs `copilot` installed, credentials, and the network.
    #[test]
    #[ignore = "requires an installed, authenticated copilot"]
    fn copilot_prompt_finishes_a_real_turn() {
        let binary =
            crate::command_env::find_executable("copilot").expect("copilot is not installed");
        let (events, event_rx) = crate::driver::test_event_channel();
        let driver = CopilotDriver::start(
            DriverStartOptions {
                eval: None,
                sandbox: None,
                allow_model_fallback: false,
                ephemeral: false,
                binary,
                cwd: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")),
                mode: RuntimeMode::FullAccess,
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
                provider_cursor: None,
            },
            events,
        )
        .expect("the Copilot session should open");

        loop {
            let event = event_rx
                .recv_timeout(Duration::from_secs(60))
                .expect("the agent should report its session");
            match event {
                DriverEvent::Connected {
                    provider_cursor: Some(ProviderResumeCursor::Copilot { .. }),
                } => break,
                DriverEvent::Error(error) => panic!("the agent reported: {error}"),
                _ => {}
            }
        }
        driver.prompt("hi".into());
        let mut finished = None;
        while let Ok(event) = event_rx.recv_timeout(Duration::from_secs(120)) {
            match event {
                DriverEvent::TurnFinished { success, .. } => {
                    finished = Some(success);
                    break;
                }
                DriverEvent::Error(error) => panic!("the agent reported: {error}"),
                _ => {}
            }
        }
        assert_eq!(finished, Some(true));
    }

    /// Proves steering through the actual driver: an immediate-mode
    /// `session.send` while the shell tool sleeps lands inside the same turn
    /// — one SteerAccepted, one TurnFinished, and a reply that honors both
    /// instructions. Ignored by default: needs the CLI installed,
    /// credentials, and the network.
    #[test]
    #[ignore = "requires an installed, authenticated copilot"]
    fn copilot_steering_folds_a_mid_turn_message_into_the_running_turn() {
        let binary =
            crate::command_env::find_executable("copilot").expect("copilot is not installed");
        let (events, event_rx) = crate::driver::test_event_channel();
        let driver = CopilotDriver::start(
            DriverStartOptions {
                eval: None,
                sandbox: None,
                allow_model_fallback: false,
                ephemeral: false,
                binary,
                cwd: std::env::temp_dir(),
                mode: RuntimeMode::FullAccess,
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
                provider_cursor: None,
            },
            events,
        )
        .expect("the Copilot session should open");

        driver.prompt(
            "Use the bash tool to run exactly `sleep 6` (nothing else). \
             After the command completes, reply with exactly: FIRST DONE"
                .into(),
        );

        let mut text = String::new();
        let mut steered = false;
        let mut steer_accepted = false;
        let mut turns_finished = 0;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
        while std::time::Instant::now() < deadline {
            let Ok(event) = event_rx.recv_timeout(std::time::Duration::from_secs(5)) else {
                // Quiet after the turn settled means no second turn is coming.
                if turns_finished == 1 {
                    break;
                }
                continue;
            };
            match event {
                DriverEvent::RichActivity(item) if !steered && !item.complete => {
                    // The tool is running: the turn is unambiguously live.
                    steered = true;
                    driver.steer(
                        "ADDITIONAL INSTRUCTION: end your very next reply \
                         with the word BANANA."
                            .into(),
                    );
                }
                DriverEvent::SteerAccepted {
                    message,
                    sent_by_task: None,
                    ..
                } => {
                    assert!(message.contains("BANANA"));
                    steer_accepted = true;
                }
                DriverEvent::SteerRejected { reason, .. } => {
                    panic!("the steer should be accepted, got rejection: {reason}");
                }
                DriverEvent::TextDelta(delta) => text.push_str(&delta),
                DriverEvent::TurnFinished { success, .. } => {
                    assert!(success, "the turn should settle successfully");
                    turns_finished += 1;
                }
                DriverEvent::Error(error) => panic!("the agent reported: {error}"),
                _ => {}
            }
        }

        assert!(steered, "the probe never saw the tool start");
        assert!(steer_accepted, "the driver should acknowledge the steer");
        assert_eq!(
            turns_finished, 1,
            "a steered message must not settle a second turn"
        );
        assert!(
            text.contains("BANANA"),
            "the steered instruction should shape the same turn's reply, got {text:?}"
        );
    }
}
