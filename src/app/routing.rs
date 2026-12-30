//! Auto model routing: a draft whose model selection is Auto asks the
//! daemon's evaluation model to classify its first prompt, and the daemon
//! resolves that classification through the user's class map to a concrete
//! provider/model/effort. Subsequent turns can adjust reasoning effort and,
//! with adaptive routing enabled, hand Hard tasks to the workhorse model.
//! Judgments run before a prompt, using the previous settled turn and the
//! next request; streamed phase labels never select a model.
//!
//! This file is the app-side seam. [`RouteStartPlan`] snapshots everything
//! the resolved provider's start request needs while probes and settings are
//! on the UI thread; the blocking route call and provider spawn then run
//! inside `prepare_submission` like every other first-turn start. The
//! classifier only names the kind of work — provider eligibility, the
//! binary, model traits, and the final start request are ordinary app code
//! here, the same as an unpicked provider default.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::anyhow;
use serde_json::{Value, json};
use uuid::Uuid;
use waku_client::routing::{
    ModelHandoff, model_handoff_class, model_handoff_questions, model_handoff_targets,
    turn_effort_question,
};
use waku_protocol::eval::EvalAnswer;
use waku_protocol::model::{ProviderKind, ProviderModelOption, ProviderResumeCursor, RuntimeMode};
use waku_protocol::routing::{RouteCandidate, RouteDecision, RouteTarget, TaskClass};

use super::runtime::start_driver;
use super::*;

/// How a first turn's provider start is chosen: a request built at accept
/// time, or a routing plan that resolves through the eval backend first.
pub(super) enum SessionStartPlan {
    Direct(anyhow::Result<DriverStartRequest>),
    Routed(Box<RouteStartPlan>),
}

const ROUTE_RESPONSE_FAILED: &str = "route-response-failed";
const ROUTED_PROVIDER_UNAVAILABLE: &str = "routed-provider-unavailable";

pub(super) fn is_start_fallback(decision: &RouteDecision) -> bool {
    matches!(
        decision.reason.as_str(),
        ROUTE_RESPONSE_FAILED | ROUTED_PROVIDER_UNAVAILABLE
    )
}

/// Older tasks could start on the draft's provider with Auto still set.
/// The optimistic first turn alone is not evidence of a provider start.
pub(super) fn pending_auto_route(session: &AgentSession) -> bool {
    session.auto_route
        && session.provider_cursor.is_none()
        && !session.turns.iter().any(|turn| turn.provider_turn_started)
}

/// Everything needed to route a draft's first prompt and start the resolved
/// provider, captured while the session's own state is still on the UI
/// thread. Provider/model-dependent request fields resolve after the daemon
/// answers; everything else is carried verbatim.
pub(super) struct RouteStartPlan {
    session_id: Uuid,
    /// The user-visible prompt text the classifier sees — never
    /// provider-resolved syntax.
    prompt: String,
    project: Option<String>,
    candidates: Vec<RouteCandidate>,
    last_used: Option<RouteTarget>,
    /// The session's daemon: serves the RouteTask RPC and the provider start.
    daemon: waku_client::DaemonSupervisor,
    event_wake: smol::channel::Sender<()>,
    /// Per-candidate CLI path — the local probe's path, or the remote host's
    /// override/command fallback, mirroring `provider_binary_for_session`.
    binaries: BTreeMap<ProviderKind, Option<PathBuf>>,
    /// Per-candidate default model id for routes that land on a provider
    /// default (`model: None`).
    preferred_models: BTreeMap<ProviderKind, Option<String>>,
    /// The draft's resolved preset — only reused when the route keeps the
    /// session on the provider the preset belongs to.
    agent_preset: Option<String>,
    deepseek_preferred_preset: Option<String>,
    provider_cursor: Option<ProviderResumeCursor>,
    /// The session's own history should be readable by its agent (a switch
    /// or a side chat) even with the cross-task agent tools off.
    read_own_transcript: bool,
    mode: RuntimeMode,
    computer_use_enabled: bool,
    /// The user's remembered (effort, tier, window) triples, so the routed
    /// model starts with the traits last picked for it.
    remembered_traits: Vec<waku_client::persistence::RememberedModelTraits>,
    /// The draft's own start request — the fallback when the route RPC
    /// itself fails. The daemon's route never fails hard; transport can.
    fallback: anyhow::Result<DriverStartRequest>,
}

pub(super) struct StartedRoute {
    pub decision: RouteDecision,
    pub service_tier: Option<String>,
    pub context_window: Option<String>,
}

impl RouteStartPlan {
    /// Route the prompt, then start either the resolved provider or the
    /// draft's fallback. Return the decision for the request that started.
    pub(super) fn route_and_start(
        self,
        cwd: PathBuf,
        stage: &StageReporter,
        task_registration: Option<(Project, AgentSession)>,
    ) -> anyhow::Result<(StartedRoute, PreparedDriver)> {
        SubmissionStage::Routing.report(stage);
        let routed = self
            .route()
            .map_err(|_| ROUTE_RESPONSE_FAILED)
            .and_then(|decision| {
                self.start_request(&decision.target)
                    .map(|request| (decision, request))
                    .map_err(|_| ROUTED_PROVIDER_UNAVAILABLE)
            });
        let (mut decision, request) = match routed {
            Ok(routed) => routed,
            Err(reason) => {
                eprintln!(
                    "Auto routing fallback for task {}: {reason}",
                    self.session_id
                );
                let request = self.fallback?;
                let decision = RouteDecision {
                    target: RouteTarget {
                        provider: request.provider,
                        model: None,
                        effort: None,
                    },
                    class: None,
                    applied_class: None,
                    class_confidence: None,
                    phased: false,
                    reason: reason.to_owned(),
                    backend: None,
                    eval_latency_ms: None,
                };
                (decision, request)
            }
        };
        decision.target.model.clone_from(&request.options.model);
        decision
            .target
            .effort
            .clone_from(&request.options.reasoning_effort);
        // Registration must precede startup. Keep Auto pending in that row
        // until startup succeeds and the desktop commits the outcome.
        let task_registration = task_registration.map(|(project, mut session)| {
            if session.provider != decision.target.provider {
                session.agent_preset = None;
            }
            (project, session)
        });
        let started_route = StartedRoute {
            decision,
            service_tier: request.options.service_tier.clone(),
            context_window: request.options.context_window.clone(),
        };
        SubmissionStage::Starting.report(stage);
        start_driver(request, cwd, task_registration).map(|driver| (started_route, driver))
    }

    fn route(&self) -> anyhow::Result<RouteDecision> {
        match self.daemon.client().request(
            Uuid::nil(),
            self.session_id,
            waku_client::Command::RouteTask {
                prompt: self.prompt.clone(),
                project: self.project.clone(),
                candidates: self.candidates.clone(),
                last_used: self.last_used.clone(),
            },
        )? {
            waku_client::ResponsePayload::RouteDecision { decision } => Ok(decision),
            _ => Err(anyhow!("the daemon returned an invalid route response")),
        }
    }

    /// The resolved target's start request — `driver_start_request_for_session`
    /// with provider, model, and traits substituted for the route's answer.
    /// `options.cwd` is a placeholder; `start_driver` fills in the
    /// materialized workspace path.
    fn start_request(&self, target: &RouteTarget) -> anyhow::Result<DriverStartRequest> {
        let provider = target.provider;
        let binary = self
            .binaries
            .get(&provider)
            .cloned()
            .flatten()
            .ok_or_else(|| {
                anyhow!(tr!(
                    "errors.provider_not_found",
                    provider = provider.display_name()
                ))
            })?;
        let model = target
            .model
            .clone()
            .or_else(|| self.preferred_models.get(&provider).cloned().flatten());
        let (remembered_effort, service_tier, context_window) = model
            .as_deref()
            .map(|model| {
                waku_client::persistence::remembered_model_traits_for(
                    &self.remembered_traits,
                    provider,
                    model,
                )
            })
            .unwrap_or_default();
        // The route's own effort wins; the remembered triple is the fallback
        // for targets — last-used, provider defaults — that name none.
        let reasoning_effort = target.effort.clone().or(remembered_effort);
        // A preset belongs to its provider: a route that stays keeps it, a
        // route that moved providers drops it — the same rule `choose_model`
        // applies on a provider switch. DeepSeek alone has presets, so only
        // it can gain one.
        let agent_preset = if provider == ProviderKind::DeepSeek {
            self.agent_preset
                .clone()
                .or_else(|| self.deepseek_preferred_preset.clone())
        } else {
            None
        };
        Ok(DriverStartRequest {
            session_id: self.session_id,
            provider,
            binary: ProviderBinary::Resolved(binary),
            options: DriverStartOptions {
                // Filled by `start_driver` once `binary` resolves.
                binary: PathBuf::new(),
                cwd: PathBuf::new(),
                mode: self.mode,
                model,
                reasoning_effort,
                service_tier,
                context_window,
                agent_preset,
                computer_use_enabled: self.computer_use_enabled,
                read_own_transcript: self.read_own_transcript,
                provider_cursor: self.provider_cursor.clone(),
            },
            event_wake: self.event_wake.clone(),
            daemon: self.daemon.clone(),
        })
    }
}

/// Snapshot a follow-up prompt's effort and optional model-handoff judgment
/// on the UI thread. The daemon call runs inside background preparation.
pub(super) struct TurnRoutePlan {
    session_id: Uuid,
    prompt: String,
    model: String,
    efforts: Vec<ProviderModelOption>,
    default_effort: Option<String>,
    current_effort: Option<String>,
    owner: RouteDecision,
    original_model: Option<String>,
    original_effort: Option<String>,
    original_service_tier: Option<String>,
    original_context_window: Option<String>,
    handoff: Option<ModelHandoff>,
    previous_turn: Option<Value>,
    daemon: waku_client::DaemonSupervisor,
}

pub(super) struct TurnRouteDecision {
    owner: RouteDecision,
    original_model: Option<String>,
    original_effort: Option<String>,
    original_service_tier: Option<String>,
    original_context_window: Option<String>,
    handoff: Option<(ModelHandoff, TaskClass)>,
    effort: Option<String>,
}

const TURN_EFFORT_CONFIDENCE: f64 = 0.7;

impl TurnRoutePlan {
    /// One bounded background call batches independent effort and model
    /// judgments. An effort answer belongs only to the current model; a
    /// handoff uses the new model's approved or remembered effort instead.
    pub(super) fn evaluate(self) -> Option<TurnRouteDecision> {
        let mut state = json!({
            "sessionId": self.session_id,
            "nextRequest": self.prompt.chars().take(4_000).collect::<String>(),
            "model": self.model,
            "currentEffort": self.current_effort,
            "defaultEffort": self.default_effort,
            "previousTurn": self.previous_turn,
        });
        let mut questions = BTreeMap::new();
        if self.efforts.len() >= 2 {
            questions.insert("effort".to_owned(), turn_effort_question(&self.efforts));
        }
        if let Some(handoff) = &self.handoff {
            state["currentClass"] = json!(handoff.current_class(&self.model));
            state["models"] = json!({"medium": handoff.medium.target, "hard": handoff.hard.target});
            questions.extend(model_handoff_questions());
        }
        if questions.is_empty() {
            return None;
        }
        let payload = self
            .daemon
            .client()
            .request(
                Uuid::nil(),
                self.session_id,
                waku_client::Command::Evaluate {
                    state,
                    questions,
                    feature: Some(
                        if self.handoff.is_some() {
                            "route-handoff"
                        } else {
                            "route-effort"
                        }
                        .to_owned(),
                    ),
                    timeout_secs: None,
                },
            )
            .ok()?;
        let waku_client::ResponsePayload::Evaluation { evaluation } = payload else {
            return None;
        };
        let handoff = self.handoff.and_then(|handoff| {
            let current = handoff.current_class(&self.model)?;
            let class = model_handoff_class(&evaluation, current)?;
            Some((handoff, class))
        });
        let effort = match evaluation.answers.get("effort") {
            Some(EvalAnswer::Choice {
                choice,
                confidence: Some(confidence),
                ..
            }) if handoff.is_none()
                && confidence.is_finite()
                && (TURN_EFFORT_CONFIDENCE..=1.0).contains(confidence)
                && self.efforts.iter().any(|effort| &effort.id == choice)
                && self.current_effort.as_ref() != Some(choice) =>
            {
                Some(choice.clone())
            }
            _ => None,
        };
        if handoff.is_none() && effort.is_none() {
            return None;
        }
        Some(TurnRouteDecision {
            owner: self.owner,
            original_model: self.original_model,
            original_effort: self.original_effort,
            original_service_tier: self.original_service_tier,
            original_context_window: self.original_context_window,
            handoff,
            effort,
        })
    }
}

impl Waku {
    /// The installed, enabled providers Auto may pick between — the same set
    /// the model picker offers a draft on the session's own host.
    pub(super) fn route_candidates_on(&self, key: waku_client::DaemonKey) -> Vec<RouteCandidate> {
        Self::probes_on(&self.probes, key)
            .iter()
            .filter(|probe| {
                probe.installed && !self.disabled_providers_on(key).contains(&probe.provider)
            })
            .map(|probe| RouteCandidate {
                provider: probe.provider,
                models: probe.models.iter().map(|model| model.id.clone()).collect(),
            })
            .collect()
    }

    /// Whether the draft may pick Auto: routing is not disabled, the
    /// session has not started, its daemon has Jev configured, and at
    /// least one provider could take the route. The daemon check follows
    /// the session's owner — a draft in a remote project answers to the
    /// remote host's eval setup, and a host that cannot be inspected
    /// offers no row. A configured backend missing its credential still
    /// offers Auto with the row's warning: the route falls back to
    /// `last_used` and says so in the decision.
    pub(super) fn auto_route_available(&self) -> bool {
        self.state.auto_model_routing() != AutoModelRouting::Disabled
            && self.model_picker_session().is_some_and(|session| {
                let key = self.daemons.session_owner(session.id);
                !self.managed_session_is_boss(key, session.id)
                    && !session.provider_locked()
                    && self
                        .daemons
                        .supervisor(key)
                        .is_some_and(|daemon| daemon.settings().eval.is_some())
            })
            && !self
                .route_candidates_on(self.model_picker_daemon_key())
                .is_empty()
    }

    /// Auto prompts are configured directly on the Jev page, so the page
    /// stays available before a rule or another eval feature is enabled.
    pub(super) fn jev_in_use(&self) -> bool {
        true
    }

    /// Whether the eval backend on the picked session's daemon is missing
    /// the credential its Jev call requires — the picker's Auto row warns
    /// rather than failing at submit. A daemon that can't be inspected (a
    /// remote host offline) is not a warning: the backend's state is simply
    /// unknown.
    pub(super) fn jev_credential_missing(&self) -> bool {
        let Some(session) = self.model_picker_session() else {
            return false;
        };
        let Some(daemon) = self.daemons.daemon_for_session(session.id) else {
            return false;
        };
        !daemon.settings().eval_ready()
    }

    /// The plan a first Auto submission carries into `prepare_submission`:
    /// the route inputs plus every provider/model-dependent request field
    /// resolved per candidate while probes are cheap to read. `prompt` is
    /// the user-visible text, `provisional_cwd` the path the fallback
    /// request would start in before the workspace materializes.
    pub(super) fn route_start_plan_for_session(
        &self,
        session: &AgentSession,
        prompt: String,
        project: &Project,
        provisional_cwd: PathBuf,
    ) -> Option<RouteStartPlan> {
        if self.managed_session_is_boss(self.daemons.session_owner(session.id), session.id) {
            return None;
        }
        let daemon = self.daemons.daemon_for_session(session.id)?;
        let key = self.daemons.session_owner(session.id);
        let candidates = self.route_candidates_on(key);
        let binaries = candidates
            .iter()
            .map(|candidate| {
                (
                    candidate.provider,
                    self.provider_binary_for_session(session.id, candidate.provider),
                )
            })
            .collect();
        let preferred_models = candidates
            .iter()
            .map(|candidate| {
                (
                    candidate.provider,
                    self.provider_probe_on(key, candidate.provider)
                        .and_then(|probe| probe.preferred_model())
                        .map(|model| model.id.clone()),
                )
            })
            .collect();
        Some(RouteStartPlan {
            session_id: session.id,
            prompt,
            project: Some(project.display_name()),
            candidates,
            last_used: Some(RouteTarget {
                provider: self.state.last_provider,
                model: self.state.last_model.clone(),
                effort: self.state.last_reasoning_effort.clone(),
            }),
            daemon,
            event_wake: self.event_wake_tx.clone(),
            binaries,
            preferred_models,
            agent_preset: self.agent_preset_for_session(session),
            deepseek_preferred_preset: self
                .provider_probe_on(key, ProviderKind::DeepSeek)
                .and_then(|probe| probe.preferred_agent_preset())
                .map(|preset| preset.id.clone()),
            provider_cursor: session.provider_cursor.clone(),
            read_own_transcript: session.side_chat_of.is_some()
                || !session.suspended_provider_sessions.is_empty()
                || session.pending_provider_context.is_some(),
            mode: session.runtime_mode,
            computer_use_enabled: self.state.computer_use_enabled,
            remembered_traits: self.state.remembered_model_traits().to_vec(),
            fallback: self.driver_start_request_for_session(session, provisional_cwd),
        })
    }

    /// Snapshot only actionable judgments. Handoffs are opt-in, stay inside
    /// this provider, and require a previous settled turn. Ordinary Medium
    /// tasks retain only their existing effort check.
    pub(super) fn route_turn_plan_for_session(
        &self,
        session: &AgentSession,
        prompt: String,
    ) -> Option<TurnRoutePlan> {
        if self.managed_session_is_boss(self.daemons.session_owner(session.id), session.id) {
            return None;
        }
        let owner = session
            .route_decision
            .as_ref()
            .filter(|decision| !is_start_fallback(decision))?;
        let daemon = self.daemons.daemon_for_session(session.id)?;
        if !daemon.settings().eval_ready() {
            return None;
        }
        let model = self.model_metadata_for_session(session)?;
        // Any stored goal owns the effort until it is cleared, including
        // paused or completed goals. Model handoffs remain independent.
        let efforts = if session.thread_goal.is_none() {
            model.reasoning_efforts.clone()
        } else {
            Vec::new()
        };
        let handoff = self.model_handoff_for_session(session).filter(|_| {
            session
                .turns
                .last()
                .is_some_and(|turn| turn.status != TurnStatus::Running)
        });
        if efforts.len() < 2 && handoff.is_none() {
            return None;
        }
        let previous_turn = session
            .turns
            .last()
            .filter(|turn| turn.status != TurnStatus::Running)
            .map(|turn| {
                let mut state = status_markers::turn_eval_state(session, turn.id, None);
                state["finish"]["success"] = json!(turn.status == TurnStatus::Completed);
                state
            });
        Some(TurnRoutePlan {
            session_id: session.id,
            prompt,
            model: model.id.clone(),
            efforts,
            default_effort: model.default_reasoning_effort.clone(),
            current_effort: session
                .reasoning_effort
                .clone()
                .or_else(|| model.default_reasoning_effort.clone()),
            owner: owner.clone(),
            original_model: session.model.clone(),
            original_effort: session.reasoning_effort.clone(),
            original_service_tier: session.service_tier.clone(),
            original_context_window: session.context_window.clone(),
            handoff,
            previous_turn,
            daemon,
        })
    }

    fn model_handoff_for_session(&self, session: &AgentSession) -> Option<ModelHandoff> {
        let probe =
            self.provider_probe_on(self.daemons.session_owner(session.id), session.provider)?;
        let current_model = session.model.as_deref()?;
        model_handoff_targets(
            self.state.phase_routing_enabled,
            session.route_decision.as_ref(),
            session.provider,
            current_model,
            self.state.provider_route_classes.get(&session.provider),
            &self.state.route_classes,
            &probe.models,
        )
    }

    /// Apply only a still-owned decision to the driver that will receive
    /// this prompt. Refusal restores all model traits and records no move.
    pub(super) fn apply_turn_route_decision(
        &mut self,
        session_id: Uuid,
        decision: TurnRouteDecision,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
        else {
            return;
        };
        if self.managed_session_is_boss(self.daemons.session_owner(session.id), session.id)
            || session.route_decision.as_ref() != Some(&decision.owner)
            || session.model != decision.original_model
            || session.reasoning_effort != decision.original_effort
            || session.service_tier != decision.original_service_tier
            || session.context_window != decision.original_context_window
        {
            return;
        }
        // A goal may have been set while the evaluation was in flight.
        let effort = decision.effort.filter(|_| session.thread_goal.is_none());
        let handoff = decision.handoff.filter(|(expected, _)| {
            self.model_handoff_for_session(session).as_ref() == Some(expected)
        });
        if handoff.is_none() && effort.is_none() {
            return;
        }
        let previous = (
            session.model.clone(),
            session.reasoning_effort.clone(),
            session.service_tier.clone(),
            session.context_window.clone(),
        );
        let provider = session.provider;
        let target = handoff
            .as_ref()
            .and_then(|(handoff, class)| handoff.target(*class).cloned());
        let traits = target
            .as_ref()
            .and_then(|target| target.target.model.as_deref())
            .map(|model| self.state.model_traits_for(provider, model));
        let Some(session) = self.state.session_mut(session_id) else {
            return;
        };
        if let Some(target) = &target {
            session.model.clone_from(&target.target.model);
            let (effort, tier, window) = traits.unwrap_or_default();
            session.reasoning_effort = target.target.effort.clone().or(effort);
            session.service_tier = tier;
            session.context_window = window;
        } else if let Some(effort) = effort {
            session.reasoning_effort = Some(effort);
        }
        // The configured-prompt command validates this selection before
        // provider execution. Applying it here would block the UI on IPC
        // and could silently fall back to settings the prompt did not select.
        let mut class_record = None;
        if let Some(session) = self.state.session_mut(session_id) {
            session.updated_at = unix_time();
            if let Some((_, class)) = handoff {
                let from = previous.0.as_deref().unwrap_or("default");
                let to = session.model.as_deref().unwrap_or("default");
                session.messages.push(Message::new(
                    MessageRole::System,
                    tr!("transcript.model_handoff", from = from, to = to),
                ));
                if let Some(target) = target {
                    class_record = Some((
                        class,
                        target.provider_map,
                        RouteTarget {
                            provider,
                            model: session.model.clone(),
                            effort: session.reasoning_effort.clone(),
                        },
                    ));
                }
            }
        }
        self.record_model_configuration(session_id, true);
        self.state.mark_session_dirty(session_id);
        if let Some((class, provider_map, target)) = class_record {
            self.record_route_class(session_id, class, provider_map, target, cx);
        }
    }

    /// Log that the user replaced an Auto-routed model by hand — the decision
    /// log's `route-override` feature pairs the override with the route that
    /// started the session.
    pub(super) fn record_route_override(
        &self,
        session_id: Uuid,
        provider: ProviderKind,
        model: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(daemon) = self.daemon_for_session(session_id) else {
            return;
        };
        let target = RouteTarget {
            provider,
            model,
            effort: None,
        };
        cx.background_executor()
            .spawn(async move {
                // The override is telemetry: a lost record must not disturb
                // the model change the user just made.
                let _ = daemon.client().request(
                    Uuid::nil(),
                    session_id,
                    waku_client::Command::RecordRouteOverride { session_id, target },
                );
            })
            .detach();
    }

    /// Log that phase routing moved a session onto a class-map target inside
    /// its provider — the `route-class` record pairs with the session-start
    /// `route` record so the settings counts can split mid-session routes
    /// from intake ones. `provider_map` records whether the provider's own
    /// class map or a global entry naming it supplied the target.
    pub(super) fn record_route_class(
        &self,
        session_id: Uuid,
        class: TaskClass,
        provider_map: bool,
        target: RouteTarget,
        cx: &mut Context<Self>,
    ) {
        let Some(daemon) = self.daemon_for_session(session_id) else {
            return;
        };
        cx.background_executor()
            .spawn(async move {
                // Same posture as `record_route_override`: a lost record
                // must not disturb the model move it describes.
                let _ = daemon.client().request(
                    Uuid::nil(),
                    session_id,
                    waku_client::Command::RecordRouteClass {
                        session_id,
                        class,
                        target,
                        provider_map,
                    },
                );
            })
            .detach();
    }
}
