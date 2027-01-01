//! Durable mutations shared by Boss Chat routing and result producers.

use anyhow::{Context, ensure};
use uuid::Uuid;
use waku_protocol::boss::{BossEmployee, BossState};
use waku_protocol::boss_chat::{
    AcceptedSubmission, AnswerIntent, Appearance, ChatReadPosition, ChatViewport, CompletionScope, CoordinatorTurn, Event, EventContent, Intent,
    Prompt, Request, RequestNotice, RequestStatus, Routing,
};

use crate::BossService;

pub(crate) fn recovery_origin(state: &BossState, coordinator: Uuid, id: Uuid) -> Option<Uuid> {
    state.chat_requests.iter().find(|request| request.coordinator_session == Some(coordinator))?
        .recovery_prompts.get(&id).copied()
}

fn is_latest_request_input(prompts: &[Prompt], request: &Request, origin: Uuid) -> bool {
    prompts.iter().rev()
        .find(|prompt| request.coordinator_turn(prompt.id).is_some())
        .is_some_and(|prompt| prompt.id == origin)
}

pub(crate) fn chat_handoff_target(state: &BossState, id: Uuid) -> Option<Uuid> {
    let request = state.chat_requests.iter().find(|request| {
        request.handoff_turns.contains(&id)
            && matches!(request.status, RequestStatus::Active | RequestStatus::Blocked)
            && request.coordinator_turn(id) == Some(CoordinatorTurn::Pending)
    })?;
    let current = request.employees.get(request.current_employees_from..)?;
    state.outcomes.iter()
        .filter(|outcome| !outcome.terminal())
        .flat_map(|outcome| outcome.pending_handoffs())
        .find(|handoff| handoff.id == id && current.contains(&handoff.assignment))?;
    request.coordinator_session
}

pub(crate) fn superseded_internal_report(state: &BossState, coordinator: Uuid, id: Uuid) -> bool {
    state.chat_requests.iter().any(|request| {
        if request.coordinator_session != Some(coordinator) {
            return false;
        }
        if request.handoff_turns.contains(&id) {
            return chat_handoff_target(state, id) != Some(coordinator);
        }
        request.internal_reports.contains(&id)
            && request.recovery_prompts.get(&id).is_none_or(|&origin| {
                !is_latest_request_input(&state.chat_prompts, request, origin)
            })
    })
}

impl BossService {
    /// Older versions acknowledged the completion report without queuing the
    /// follow-up. Recover only outstanding work on a live request. A failed
    /// or uncertain turn already has a receipt and must not be sent again.
    pub fn reserve_outstanding_chat_handoffs(&self) -> anyhow::Result<()> {
        if !self.has_outcomes() {
            return Ok(());
        }
        self.update(|state| {
            let mut affected = std::collections::HashSet::new();
            let mut pending = Vec::new();
            // A queued local-write approval is a real human decision, even
            // when no provider has started to raise a runtime permission.
            for employee in state.employees.iter().filter(|e| waiting_for_local_approval(e)) {
                if let Some(assignment) = &employee.assignment {
                    affected.insert(assignment.outcome_id);
                }
            }
            for outcome in state.outcomes.iter().filter(|outcome| !outcome.terminal()) {
                let before = pending.len();
                pending.extend(outcome.pending_handoffs().map(|h| (h.assignment, h.id)));
                if pending.len() != before || outcome.completion_conflict.is_some() {
                    affected.insert(outcome.id);
                }
            }
            for (session, id) in pending {
                if let Some(employee) = state.employees.iter().chain(state.retired_employees.iter())
                    .find(|employee| employee.session_id == session).cloned()
                {
                    reserve_chat_handoff(state, &employee, id);
                }
            }
            for outcome in affected {
                reconcile_chat_outcome(state, outcome)?;
            }
            Ok(())
        })
    }

    pub fn discard_superseded_internal_report(&self, coordinator: Uuid, id: Uuid) -> anyhow::Result<bool> {
        if !self.is_superseded_internal_report(coordinator, id) {
            return Ok(false);
        }
        self.update(|state| {
            if let Some(request) = state.chat_requests.iter_mut().find(|request| {
                request.coordinator_session == Some(coordinator) && request.recovery_prompts.contains_key(&id)
                    && request.coordinator_turn(id) == Some(CoordinatorTurn::Pending)
            }) {
                request.set_coordinator_turn(id, CoordinatorTurn::Settled(true));
                let request_id = request.id;
                reconcile_chat_request(state, request_id)?;
            }
            Ok(())
        })?;
        Ok(true)
    }

    /// Keep the presentation of quiet Boss cards even if the session mirror
    /// goes away. Some handoff and chain cards have no associated request.
    pub fn record_chat_card(
        &self,
        target: Uuid,
        message: &waku_protocol::model::Message,
    ) -> anyhow::Result<()> {
        use waku_protocol::model::TranscriptNotice;
        ensure!(!message.hidden && matches!(message.notice,
            Some(TranscriptNotice::BossAnswer { .. }
                | TranscriptNotice::BossDecision { .. }
                | TranscriptNotice::BossNeedsHandoff { .. }
                | TranscriptNotice::BossOutcomeCompleted { .. })),
            "expected a visible Boss Chat card");
        self.update(|state| {
            ensure!(state.session_id == Some(target), "Boss Chat session changed");
            if state.chat_timeline.messages.contains_key(&message.id)
                || state.chat_timeline.cleared_card_ids.contains(&message.id)
            {
                return Ok(());
            }
            if !state.chat_appearances.iter().any(|row| row.id == message.id) {
                if state.chat_events.iter().any(|event| event.id == message.id) {
                    return Ok(());
                }
                state.chat_appearances.push(original_appearance(message.id));
            }
            state.chat_timeline.messages.insert(message.id, message.clone());
            Ok(())
        })
    }

    /// Record the prompt and reserve a request identity before evaluating it.
    pub fn register_chat_prompt(&self, prompt: Prompt) -> anyhow::Result<()> {
        self.register_chat_prompt_inner(prompt, None)
    }

    #[cfg(test)]
    pub(crate) fn seed_chat_request(&self, prompt: Prompt, session: Uuid) -> anyhow::Result<()> {
        use waku_protocol::model::{Message, MessageRole};
        let id = prompt.id;
        let mut message = Message::new(MessageRole::User, prompt.text.clone());
        message.id = id;
        let request_id = prompt.reply_to.and_then(|parent| {
            self.document().chat_events.iter().find(|event| event.id == parent).map(|event| event.request_id)
        }).unwrap_or(id);
        self.accept_chat_submission(prompt, session, message)?;
        self.route_chat_prompt(id, Routing::Routed { request_id })?;
        if request_id == id && !self.document().chat_requests.iter().any(|r| r.id == id && r.coordinator_session.is_some()) {
            self.bind_chat_coordinator(id, session, None)?;
        }
        Ok(())
    }

    pub fn accept_chat_submission(
        &self,
        prompt: Prompt,
        source: Uuid,
        message: waku_protocol::model::Message,
    ) -> anyhow::Result<()> {
        self.accept_configured_chat_submission(prompt, source, message, None)
    }

    pub fn accept_configured_chat_submission(
        &self,
        prompt: Prompt,
        source: Uuid,
        message: waku_protocol::model::Message,
        configuration: Option<waku_protocol::PromptConfiguration>,
    ) -> anyhow::Result<()> {
        ensure!(
            message.id == prompt.id && message.content == prompt.text
                && !message.hidden && message.role == waku_protocol::model::MessageRole::User,
            "Boss Chat submission payload does not match its prompt"
        );
        self.register_chat_prompt_inner(prompt, Some((source, message, configuration)))
    }

    fn register_chat_prompt_inner(
        &self,
        mut prompt: Prompt,
        submission: Option<(Uuid, waku_protocol::model::Message, Option<waku_protocol::PromptConfiguration>)>,
    ) -> anyhow::Result<()> {
        self.update(|state| {
            let existing = state.chat_prompts.iter().find(|row| row.id == prompt.id);
            if let Some(existing) = existing {
                ensure!(
                    existing.text == prompt.text
                        && existing.project_id == prompt.project_id
                        && existing.reply_to == prompt.reply_to
                        && existing.reply_appearance == prompt.reply_appearance,
                    "Boss Chat submission ID already belongs to a different prompt"
                );
            }
            // A request panel addresses the request itself, even after Clear
            // removed its opening appearance. Only accept known coordinators.
            if let (Some(id), None) = (prompt.reply_to, prompt.reply_appearance) {
                ensure!(
                    state.chat_requests.iter().any(|request| {
                        request.id == id && request.coordinator_session.is_some()
                    }),
                    "unknown Boss Chat request coordinator"
                );
            }
            if let Some((source, message, configuration)) = submission {
                if let Some(saved) = state
                    .chat_submissions
                    .iter()
                    .find(|row| row.id == prompt.id)
                {
                    ensure!(
                        saved.message.content == message.content
                            && saved.message.display_content == message.display_content
                            && saved.message.attachments == message.attachments
                            && saved.message.atoms == message.atoms,
                        "Boss Chat submission ID already belongs to a different payload"
                    );
                    return Ok(());
                }
                ensure!(
                    state.session_id == Some(source),
                    "Boss Chat session changed"
                );
                if prompt.text == waku_protocol::boss_chat::APPROVE_PROPOSAL {
                    let original = state.chat_events.iter().find(|event| {
                        Some(event.id) == prompt.reply_to
                            && event.content.is_proposal()
                            && state.chat_requests.iter().any(|request| {
                                request.id == event.request_id
                                    && request.status != RequestStatus::Cancelled
                            })
                    }).context("The quoted proposal is unavailable or its request was cancelled")?;
                    ensure!(
                        !state.chat_events.iter().filter(|event| {
                            event.request_id == original.request_id && event.content.is_proposal()
                        }).any(|event| {
                            event.parent_id.and_then(|parent| {
                                state.chat_prompts.iter().find(|reply| reply.id == parent)
                            }).and_then(|reply| event.revised_proposal_target(reply))
                                == Some(original.id)
                        }),
                        "This proposal has been superseded"
                    );
                    ensure!(
                        !state.chat_prompts.iter().any(|other| {
                            other.id != prompt.id && other.reply_to == prompt.reply_to
                                && other.text == prompt.text
                        }),
                        "This proposal already has an approval"
                    );
                }
                let quote = match (prompt.reply_to, prompt.reply_appearance) {
                    (Some(event_id), Some(appearance_id)) => Some(crate::boss::chat_reply_context(
                        state,
                        waku_protocol::boss_chat::ReplyTarget {
                            event_id,
                            appearance_id,
                        },
                    )?),
                    (_, None) => None,
                    _ => anyhow::bail!("reply requires both event and appearance"),
                };
                // A retry after Clear can finish intake but cannot recreate the row.
                if existing.is_none() || state.chat_appearances.iter().any(|row| row.id == prompt.id) {
                    state.chat_timeline.messages.insert(prompt.id, message.clone());
                }
                state.chat_submissions.push(AcceptedSubmission {
                    configuration,
                    id: prompt.id,
                    message,
                    quote,
                });
            }
            if existing.is_some() {
                return Ok(());
            }
            ensure!(
                prompt.routing == Routing::Pending,
                "new prompt must be pending"
            );
            ensure!(!prompt.text.trim().is_empty(), "prompt cannot be empty");
            ensure!(
                !state.chat_events.iter().any(|event| event.id == prompt.id),
                "Boss Chat event ID already used"
            );
            match (prompt.reply_to, prompt.reply_appearance) {
                (Some(event), Some(appearance)) => {
                    ensure!(
                        state.chat_appearances.iter().any(|row| {
                            row.id == appearance && row.event_id == event
                        }),
                        "unknown reply appearance"
                    );
                }
                (_, None) => {}
                _ => anyhow::bail!("reply requires both event and appearance"),
            }
            // Compute display text from the accepted source, never from client input
            // or the private routing receipt.
            prompt.reply_excerpt = prompt.reply_target()
                .and_then(|target| crate::boss::chat_reply_excerpt(state, target.event_id));
            state.chat_appearances.push(original_appearance(prompt.id));
            state.chat_requests.push(new_chat_request(prompt.id, prompt.project_id, None));
            state.chat_prompts.push(prompt);
            Ok(())
        })
    }

    pub fn set_chat_request_project(&self, coordinator: Uuid, project: Uuid) -> anyhow::Result<()> {
        self.update(|state| {
            let request = state.chat_requests.iter_mut().find(|request| {
                request.coordinator_session == Some(coordinator)
                    && matches!(request.status, RequestStatus::Active | RequestStatus::Blocked)
            }).context("an active Boss Chat request is required")?;
            request.project_id.get_or_insert(project);
            Ok(())
        })
    }

    /// Record the routing result. An unadmitted follow-up whose target was
    /// cancelled gets an independent question with the same prompt identity.
    pub fn route_chat_prompt(&self, id: Uuid, routing: Routing) -> anyhow::Result<Routing> {
        let mut recorded = routing.clone();
        self.update(|state| {
            let index = state
                .chat_prompts
                .iter()
                .position(|row| row.id == id)
                .context("unknown Boss Chat prompt")?;
            let prompt = &state.chat_prompts[index];
            let routing = if let Routing::Classified {
                request_id,
                intent: Intent::FollowUp | Intent::Decision,
            } = routing
                && request_id != id
                && (prompt.routing.request_id().is_none() || prompt.routing == routing)
                && let Some(cancelled) = state.chat_requests.iter().find(|row| {
                    row.id == request_id
                        && row.status == RequestStatus::Cancelled
                        && !row.coordinator_turns.contains_key(&id)
                })
            {
                if prompt.text == waku_protocol::boss_chat::APPROVE_PROPOSAL {
                    recorded = Routing::Clarify { message: "The proposal's request was cancelled.".into() };
                    state.chat_prompts[index].routing = recorded.clone();
                    return Ok(());
                }
                let project_id = prompt.project_id.or(cancelled.project_id);
                // A distinct, unadmitted reply can still be answered using
                // the cancelled work as context. An admitted turn keeps its
                // original receipt, including on retry.
                if prompt.routing == routing {
                    state.chat_requests.push(new_chat_request(id, project_id, None));
                } else if let Some(provisional) =
                    state.chat_requests.iter_mut().find(|row| row.id == id)
                {
                    provisional.project_id = project_id;
                }
                Routing::Classified { request_id: id, intent: Intent::Question }
            } else if prompt.routing.request_id().is_some() {
                // Another submission or cancellation committed the route
                // while this caller was waiting for its evaluation.
                recorded = prompt.routing.clone();
                return Ok(());
            } else if prompt.routing == routing {
                return Ok(());
            } else {
                routing
            };
            recorded = routing.clone();
            if let Some(request_id) = routing.request_id() {
                ensure!(
                    state.chat_requests.iter().any(|row| row.id == request_id),
                    "unknown routing target"
                );
                if request_id != id {
                    let provisional = state
                        .chat_requests
                        .iter()
                        .find(|row| row.id == id)
                        .context("missing provisional request")?;
                    ensure!(
                        provisional.status == RequestStatus::Received && provisional.version == 0,
                        "provisional request has already changed"
                    );
                    ensure!(
                        !state
                            .chat_prompts
                            .iter()
                            .any(|row| { row.routing.request_id() == Some(id) })
                            && !state.chat_events.iter().any(|row| row.request_id == id),
                        "provisional request already has related work"
                    );
                    state.chat_requests.retain(|row| row.id != id);
                }
            }
            state.chat_prompts[index].routing = routing;
            Ok(())
        })?;
        Ok(recorded)
    }

    /// Daemon notifications and approved Counsel messages need their own
    /// coordinator, but must never be presented as human-authored input.
    /// The parked message and its dispatch receipt commit together.
    pub fn start_background_request(
        &self,
        id: Uuid,
        text: String,
        session: Uuid,
        host: Option<&mut dyn crate::SessionCommit>,
    ) -> anyhow::Result<()> {
        let change = |state: &mut BossState| {
            ensure!(!state.chat_requests.iter().any(|r| r.id == id)
                && !state.chat_prompts.iter().any(|p| p.id == id),
                "Boss request ID already in use");
            let mut request = new_chat_request(id, None, Some(session));
            request.coordinator_session = Some(session);
            request.set_coordinator_turn(id, CoordinatorTurn::Pending);
            state.chat_requests.push(request);
            state.chat_prompts.push(Prompt {
                id,
                text,
                submitted_at: waku_protocol::model::unix_time_millis(),
                project_id: None,
                reply_to: None,
                reply_appearance: None,
                reply_excerpt: None,
                routing: Routing::Routed { request_id: id },
            });
            Ok(())
        };
        if let Some(host) = host {
            self.update_with_session(change, host)
        } else {
            self.update(change)
        }
    }

    /// Atomically publish a coordinator with its request and task shell.
    pub fn bind_chat_coordinator(
        &self,
        request_id: Uuid,
        session: Uuid,
        host: Option<&mut dyn crate::SessionCommit>,
    ) -> anyhow::Result<()> {
        self.bind_chat_coordinator_with_turn(request_id, session, None, host)
    }

    /// Commit the first dispatch intent with the coordinator's task shell.
    pub fn bind_chat_coordinator_with_turn(
        &self,
        request_id: Uuid,
        session: Uuid,
        prompt_id: Option<Uuid>,
        host: Option<&mut dyn crate::SessionCommit>,
    ) -> anyhow::Result<()> {
        let change = |state: &mut BossState| {
            if let Some(id) = prompt_id {
                ensure!(
                    state.chat_prompts.iter().any(|prompt| {
                        prompt.id == id
                            && matches!(prompt.routing,
                                Routing::Classified { request_id: target, intent }
                                if target == request_id && !matches!(intent, Intent::Status | Intent::Cancel))
                    }),
                    "Boss Chat dispatch has no matching classified prompt"
                );
            }
            let request = state
                .chat_requests
                .iter_mut()
                .find(|row| row.id == request_id)
                .context("unknown Boss Chat request")?;
            ensure!(
                request.coordinator_session.is_none(),
                "Boss Chat request already has a coordinator"
            );
            ensure!(
                matches!(
                    request.status,
                    RequestStatus::Received | RequestStatus::Active | RequestStatus::Blocked
                ),
                "Boss Chat request has already ended"
            );
            // Binding changes ownership even when the status was already Active.
            update_request_status(request, RequestStatus::Active, true)?;
            request.coordinator_session = Some(session);
            request.boss_sessions.push(session);
            if let Some(id) = prompt_id {
                request.set_coordinator_turn(id, CoordinatorTurn::Pending);
                if state.chat_timeline.messages.contains_key(&id) {
                    state.chat_timeline.notices.insert(id, if id == request_id {
                        RequestNotice::Started
                    } else {
                        RequestNotice::Updated
                    });
                }
            }
            Ok(())
        };
        if let Some(host) = host {
            self.update_with_session(change, host)
        } else {
            self.update(change)
        }
    }

    pub fn transition_chat_request(
        &self,
        id: Uuid,
        expected_version: u64,
        status: RequestStatus,
    ) -> anyhow::Result<()> {
        self.update(|state| {
            let request = state
                .chat_requests
                .iter_mut()
                .find(|row| row.id == id)
                .context("unknown Boss Chat request")?;
            ensure!(request.version == expected_version, "stale request version");
            use RequestStatus::*;
            ensure!(
                matches!(
                    (request.status, status),
                    (Received, Active | Blocked | Failed | Cancelled)
                        | (Active, Blocked | Completed | Failed | Cancelled)
                        | (Blocked, Active | Completed | Failed | Cancelled)
                ),
                "invalid Boss Chat request transition"
            );
            set_request_status(request, status)?;
            if status == Cancelled {
                mark_chat_employees_cancelled(request, &mut state.employees);
            }
            Ok(())
        })
    }

    /// Persist consumption of a reply before handing it to a parked ask.
    /// A routed prompt returns its receipt on retry without issuing a turn.
    pub fn accept_chat_blocker_decision(
        &self,
        reply_id: Uuid,
        blocker_id: Uuid,
        employee_id: Uuid,
    ) -> anyhow::Result<bool> {
        let mut accepted = false;
        self.update(|state| {
            let Some(reply) = state.chat_prompts.iter_mut().find(|prompt| prompt.id == reply_id) else {
                return Ok(());
            };
            let Routing::Classified { request_id, intent: Intent::FollowUp | Intent::Decision } = reply.routing else {
                return Ok(());
            };
            if reply.reply_to != Some(blocker_id)
                || !state.chat_requests.iter().any(|request| {
                    request.id == request_id && request.status == RequestStatus::Blocked
                        && request.employees.contains(&employee_id)
                })
                || !state.chat_events.iter().any(|event| {
                    event.id == blocker_id && event.request_id == request_id && event.task_id == Some(employee_id)
                        && matches!(event.content, EventContent::Blocker { .. })
                })
                || !state.employees.iter().any(|employee| {
                    employee.session_id == employee_id && !employee.expired()
                        && employee.blocker_event_id == Some(blocker_id)
                })
            {
                return Ok(());
            }
            reply.routing = Routing::Routed { request_id };
            accepted = true;
            Ok(())
        })?;
        Ok(accepted)
    }

    /// A direct reply has a durable transport receipt, or an interruption
    /// outcome that requires the human to check before sending again.
    pub fn finish_chat_direct_intake(
        &self,
        prompt_id: Uuid,
        interrupted: bool,
        host: Option<&mut dyn crate::SessionCommit>,
    ) -> anyhow::Result<Routing> {
        let mut routing = Routing::Pending;
        let change = |state: &mut BossState| {
            let prompt = state.chat_prompts.iter_mut().find(|prompt| prompt.id == prompt_id)
                .context("unknown Boss Chat prompt")?;
            let Routing::Classified { request_id, intent: Intent::FollowUp | Intent::Decision } = prompt.routing else {
                routing = prompt.routing.clone();
                return Ok(());
            };
            routing = Routing::Routed { request_id };
            prompt.routing = routing.clone();
            if !interrupted {
                return Ok(());
            }
            let event = Event {
                id: Uuid::new_v4(),
                request_id,
                parent_id: Some(prompt_id),
                task_id: None,
                project_id: prompt.project_id,
                outcome_id: None,
                created_at: waku_protocol::model::unix_time_millis(),
                content: EventContent::Outcome {
                    completion: None,
                    text: "The daemon restarted before this Boss Chat reply confirmed delivery. Check the employee’s work before sending it again.".into(),
                },
            };
            insert_intake_outcome(state, event, prompt_id)
        };
        match host {
            Some(host) => self.update_with_session(change, host)?,
            None => self.update(change)?,
        }
        Ok(routing)
    }

    pub fn record_chat_control(
        &self,
        prompt_id: Uuid,
        request_id: Uuid,
        intent: Intent,
    ) -> anyhow::Result<Event> {
        let mut result = None;
        self.update(|state| {
            ensure!(
                matches!(intent, Intent::Status | Intent::Cancel),
                "this intent is not a direct Boss Chat control"
            );
            ensure!(
                state.chat_prompts.iter().any(|prompt| {
                    prompt.id == prompt_id
                        && prompt.routing == Routing::Classified { request_id, intent }
                }),
                "Boss Chat control has no matching classified prompt"
            );
            // The classified route supplies the control kind. Older results
            // have the same parent and request, regardless of their event ID.
            if let Some(event) = state.chat_events.iter().find(|event| {
                event.parent_id == Some(prompt_id)
                    && event.request_id == request_id
                    && event.task_id.is_none()
                    && event.outcome_id.is_none()
                    && matches!(event.content, EventContent::Outcome { .. })
            }) {
                result = Some(event.clone());
                return Ok(());
            }
            let request = state
                .chat_requests
                .iter_mut()
                .find(|request| request.id == request_id)
                .context("unknown Boss Chat request")?;
            let text = match intent {
                Intent::Status => match request.status {
                    RequestStatus::Received => "This request is waiting to start.",
                    RequestStatus::Active if request.following_up() => "Boss is following up.",
                    RequestStatus::Active => "This request is in progress.",
                    RequestStatus::Blocked => "This request is waiting for a decision.",
                    RequestStatus::Completed => "This request is complete.",
                    RequestStatus::Failed => "This request failed.",
                    RequestStatus::Cancelled => "This request was cancelled.",
                },
                Intent::Cancel => match request.status {
                    RequestStatus::Completed => "This request already completed.",
                    RequestStatus::Failed => "This request already failed.",
                    RequestStatus::Cancelled => "This request was already cancelled.",
                    _ => {
                        set_request_status(request, RequestStatus::Cancelled)?;
                        "Cancelled this request."
                    }
                },
                _ => anyhow::bail!("this intent is not a direct Boss Chat control"),
            };
            // A status question can repeat a short excerpt of an already
            // public result. Never read the private handoff or cleared history.
            let mut text = text.to_owned();
            if intent == Intent::Status && request.following_up()
                && let Some(result) = state.chat_events.iter().rev().find(|event| {
                    event.request_id == request_id && event.is_assignment_result()
                        && state.chat_timeline.events.contains(&event.id)
                        && event.task_id.is_some_and(|id| request.employees
                            .get(request.current_employees_from..).is_some_and(|current| current.contains(&id)))
                })
                && let EventContent::Outcome { text: detail, .. } = &result.content
            {
                text = format!("{}\n\n{text}", waku_protocol::boss_chat::reply_preview(detail));
            }
            let event = Event {
                id: Uuid::new_v4(),
                request_id,
                parent_id: Some(prompt_id),
                created_at: waku_protocol::model::unix_time_millis(),
                project_id: request.project_id,
                task_id: None,
                outcome_id: None,
                content: EventContent::Outcome { completion: None, text },
            };
            if intent == Intent::Cancel && request.status == RequestStatus::Cancelled {
                if let Some(origin) = state.chat_prompts.iter_mut().find(|prompt| {
                    prompt.id == request_id && prompt.routing.request_id().is_none()
                }) {
                    // Finalize the provisional association before a late
                    // evaluation can assign this prompt to other work.
                    origin.routing = Routing::Routed { request_id };
                }
                mark_chat_employees_cancelled(request, &mut state.employees);
            }
            insert_intake_outcome(state, event.clone(), prompt_id)?;
            result = Some(event);
            Ok(())
        })?;
        result.context("Boss Chat control result is unavailable")
    }

    /// Returns None for work outside Boss Chat, or whether to publish the event.
    pub fn record_chat_employee_failure(
        &self,
        employee_id: Uuid,
        report_id: Uuid,
        finished_at: Option<u64>,
        text: String,
    ) -> anyhow::Result<Option<bool>> {
        let mut recorded = None;
        self.update(|state| {
            let Some(request) = state.chat_requests.iter()
                .find(|request| request.employees.contains(&employee_id))
            else {
                return Ok(());
            };
            if request.status == RequestStatus::Cancelled {
                recorded = Some(false);
                return Ok(());
            }
            recorded = Some(record_employee_event(
                state,
                employee_id,
                report_id,
                finished_at.unwrap_or_default().saturating_mul(1000),
                EventContent::Outcome { text, completion: None },
                None,
            )?);
            Ok(())
        })?;
        Ok(recorded)
    }

    /// Publish a request result independently of the outcome and its handoffs.
    pub fn record_chat_assignment_completion(
        &self,
        employee_id: Uuid,
        report_id: Uuid,
        finished_at: Option<u64>,
        text: String,
    ) -> anyhow::Result<bool> {
        let viewport = self.live_chat_viewport();
        let mut published = false;
        self.update(|state| {
            if state.chat_events.iter().any(|saved| saved.id == report_id) {
                published = true;
                return Ok(());
            }
            let employee = state.employees.iter().chain(state.retired_employees.iter())
                .find(|employee| employee.session_id == employee_id);
            let Some(request) = state.chat_requests.iter().find(|request| {
                employee.is_none_or(|e| request.coordinator_session == Some(e.supervisor_id))
                    && human_assignment_request(state, request, employee_id)
            }) else {
                return Ok(());
            };
            let event = Event {
                id: report_id,
                request_id: request.id,
                created_at: finished_at.unwrap_or_default().saturating_mul(1000),
                parent_id: Some(request.id),
                project_id: request.project_id,
                task_id: Some(employee_id),
                outcome_id: employee.and_then(|employee| employee.assignment.as_ref())
                    .map(|assignment| assignment.outcome_id),
                content: EventContent::Outcome { text, completion: Some(CompletionScope::Assignment) },
            };
            if viewport.is_none() {
                state.chat_read_position.get_or_insert(ChatReadPosition { first_unread: None });
            }
            insert_event(state, event, viewport)?;
            published = true;
            Ok(())
        })?;
        Ok(published)
    }

    /// Returns whether the completion also needs a transcript message.
    pub fn record_chat_outcome(
        &self,
        employee_id: Uuid,
        report_id: Uuid,
        finished_at: Option<u64>,
        outcome_id: Uuid,
        text: String,
    ) -> anyhow::Result<bool> {
        let viewport = self.live_chat_viewport();
        let mut post_message = true;
        self.update(|state| {
            if let Some(saved) = state.chat_events.iter().find(|event| event.id == report_id) {
                ensure!(
                    saved.task_id == Some(employee_id)
                        && matches!(&saved.content, EventContent::Outcome { text: saved, .. } if saved == &text),
                    "Boss Chat event ID already used"
                );
                post_message = state.chat_appearances.iter().any(|row| row.id == report_id);
                return Ok(());
            }
            ensure!(
                !state.chat_prompts.iter().any(|prompt| prompt.id == report_id),
                "Boss Chat event ID already used"
            );
            let created_at = finished_at.unwrap_or_default().saturating_mul(1000);
            if !waku_protocol::boss_chat::has_proposal_heading(&text)
                && let Some(artifact) = unread_outcome_deliverable(state, employee_id, outcome_id, viewport)
            {
                state.chat_events.push(Event {
                    id: report_id,
                    request_id: artifact.request_id,
                    created_at,
                    project_id: artifact.project_id,
                    task_id: artifact.task_id,
                    outcome_id: artifact.outcome_id,
                    parent_id: Some(artifact.id),
                    content: EventContent::Outcome { text, completion: Some(CompletionScope::Outcome) },
                });
                post_message = false;
                return Ok(());
            }
            record_employee_event(
                state,
                employee_id,
                report_id,
                created_at,
                EventContent::Outcome { text, completion: Some(CompletionScope::Outcome) },
                None,
            )?;
            Ok(())
        })?;
        Ok(post_message)
    }

    /// A retried report keeps its original decision and appearance, even if the
    /// retry arrives later or the employee has since moved on.
    pub fn record_chat_decision(
        &self,
        employee: Uuid,
        id: Uuid,
        text: &str,
    ) -> anyhow::Result<bool> {
        let viewport = self.live_chat_viewport();
        let mut recorded = false;
        self.update(|state| {
            if let Some(event) = state.chat_events.iter().find(|event| event.id == id) {
                ensure!(
                    event.task_id == Some(employee) && matches!(event.content, EventContent::Decision { .. }),
                    "Boss Chat event ID already used"
                );
                recorded = true;
                return Ok(());
            }
            recorded = record_employee_event(
                state,
                employee,
                id,
                waku_protocol::model::unix_time_millis(),
                EventContent::Decision { text: text.to_owned() },
                viewport,
            )?;
            Ok(())
        })?;
        Ok(recorded)
    }

    pub fn record_chat_event(&self, event: Event) -> anyhow::Result<()> {
        self.record_chat_event_at(event, None)
    }

    pub fn record_chat_event_at(
        &self,
        event: Event,
        viewport: Option<ChatViewport>,
    ) -> anyhow::Result<()> {
        self.update(|state| insert_event(state, event, viewport))
    }

    /// Save the answer from the completion outbox under its existing report ID.
    /// Historical prompts without a conversation record still use the task transcript.
    /// Keep an accepted follow-up on the same request, including after it completed.
    /// A settled prompt ID is a receipt and must never start a second turn.
    pub fn prepare_chat_coordinator_turn(
        &self,
        request_id: Uuid,
        coordinator: Uuid,
        prompt_id: Uuid,
        intent: Intent,
    ) -> anyhow::Result<bool> {
        let mut dispatch = false;
        self.update(|state| {
            let request = state
                .chat_requests
                .iter_mut()
                .find(|request| request.id == request_id)
                .context("unknown Boss Chat request")?;
            ensure!(
                request.coordinator_session == Some(coordinator),
                "Boss Chat coordinator changed"
            );
            if let Some(turn) = request.coordinator_turn(prompt_id) {
                dispatch = turn == CoordinatorTurn::Pending
                    && request.status != RequestStatus::Cancelled;
                return Ok(());
            }
            ensure!(
                request.status != RequestStatus::Cancelled,
                "Boss Chat request was cancelled"
            );
            if matches!(
                request.status,
                RequestStatus::Completed | RequestStatus::Failed
            ) {
                ensure!(
                    matches!(intent, Intent::FollowUp | Intent::Decision),
                    "Boss Chat request has already ended"
                );
                request.current_employees_from = request.employees.len();
                request.recovery_prompts.clear();
                request.resumed_prompts.insert(prompt_id);
                set_request_status(request, RequestStatus::Active)?;
            }
            request.set_coordinator_turn(prompt_id, CoordinatorTurn::Pending);
            if state.chat_timeline.messages.contains_key(&prompt_id) {
                let notice = if request.resumed_prompts.contains(&prompt_id) {
                    RequestNotice::Resumed
                } else if prompt_id == request.id {
                    RequestNotice::Started
                } else {
                    RequestNotice::Updated
                };
                state.chat_timeline.notices.insert(prompt_id, notice);
            }
            dispatch = true;
            Ok(())
        })?;
        Ok(dispatch)
    }

    /// The transcript cannot establish the result of a prepared turn.
    /// Preserve its receipt so recovery cannot replay uncertain effects.
    pub fn record_unconfirmed_chat_turn(
        &self,
        coordinator: Uuid,
        prompt_id: Uuid,
        at: u64,
    ) -> anyhow::Result<()> {
        self.update(|state| record_missing_chat_result(
            state, coordinator, prompt_id, at, CoordinatorTurn::Unconfirmed,
        ))
    }

    pub fn record_chat_launch_failure(
        &self,
        coordinator: Uuid,
        prompt_id: Uuid,
        at: u64,
    ) -> anyhow::Result<()> {
        self.update(|state| record_missing_chat_result(
            state, coordinator, prompt_id, at, CoordinatorTurn::Settled(false),
        ))
    }

    pub fn set_answer_queue(&self, queue: std::sync::mpsc::SyncSender<Uuid>) {
        *self.answer_queue.lock() = Some(queue);
    }

    pub fn label_chat_answer(&self, id: Uuid, label: AnswerIntent) -> anyhow::Result<()> {
        self.update(|state| {
            if let Some(event) = state.chat_events.iter_mut().find(|event| event.id == id)
                && let EventContent::Answer { intent, .. } = &mut event.content
            {
                intent.get_or_insert(label);
            }
            Ok(())
        })
    }

    fn update_with_answer(
        &self,
        id: Uuid,
        change: impl FnOnce(&mut BossState) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let mut added = false;
        self.update(|state| {
            let start = state.chat_events.len();
            change(state)?;
            added = state.chat_events.iter().skip(start).any(|event| {
                event.id == id && matches!(event.content, EventContent::Answer { .. })
            });
            Ok(())
        })?;
        // Labels are optional. Never delay delivery when the evaluator is busy.
        if added && let Some(queue) = self.answer_queue.lock().as_ref() {
            let _ = queue.try_send(id);
        }
        Ok(())
    }

    /// Publish only after the planning task has been launched.
    pub fn record_chat_planning_work(
        &self,
        coordinator: Uuid,
        turn_id: Uuid,
        inputs: &[Uuid],
        plan: &waku_protocol::boss::BossPlan,
        now: u64,
    ) -> anyhow::Result<()> {
        let viewport = self.live_chat_viewport();
        self.update(|state| {
            let Some(request) = state.chat_requests.iter().find(|request| {
                request.coordinator_session == Some(coordinator)
                    && request.status != RequestStatus::Cancelled
            }) else {
                return Ok(());
            };
            let Some(parent) = inputs.iter().rev().find_map(|&id| {
                recovery_origin(state, coordinator, id).or_else(|| {
                    request.coordinator_turns.contains_key(&id).then_some(id)
                })
            }) else {
                return Ok(());
            };
            let Some(prompt) = state.chat_prompts.iter().find(|prompt| prompt.id == parent) else {
                return Ok(());
            };
            insert_event(state, Event {
                id: plan.id,
                created_at: now.saturating_mul(1000),
                request_id: request.id,
                parent_id: Some(parent),
                project_id: prompt.project_id.or(request.project_id),
                task_id: Some(plan.session_id),
                outcome_id: None,
                content: EventContent::Planning {
                    text: plan.idea.clone(),
                    coordinator_turn_id: turn_id,
                },
            }, viewport)
        })
    }

    pub fn settle_chat_coordinator_turn(
        &self,
        coordinator: Uuid,
        turn_id: Uuid,
        prompt_id: Uuid,
        completed_at: u64,
        success: bool,
        text: Option<String>,
    ) -> anyhow::Result<()> {
        self.settle_chat_coordinator_inputs(
            coordinator, turn_id, &[prompt_id], completed_at, success,
            text.into_iter().map(|text| (turn_id, text)).collect(),
        )
    }

    /// Settle all accepted steers and publish the visible messages atomically.
    pub fn settle_chat_coordinator_inputs(
        &self,
        coordinator: Uuid,
        turn_id: Uuid,
        inputs: &[Uuid],
        completed_at: u64,
        success: bool,
        messages: Vec<(Uuid, String)>,
    ) -> anyhow::Result<()> {
        let viewport = self.live_chat_viewport();
        self.update_with_answer(messages.last().map_or(turn_id, |m| m.0), |state| {
            let Some(request) = state.chat_requests.iter().find(|request| {
                request.coordinator_session == Some(coordinator)
            }) else {
                return Ok(());
            };
            // Resolution already settled successful handoffs. Any private
            // input still pending at turn end failed, regardless of prose.
            // A human steer sharing this turn still needs its own reply.
            let pending: Vec<_> = inputs.iter().copied().filter(|id| {
                request.handoff_turns.contains(id)
                    && request.coordinator_turn(*id) == Some(CoordinatorTurn::Pending)
            }).collect();
            let mut visible = inputs.iter().copied().filter(|id| !request.handoff_turns.contains(id));
            let prompt_id = visible.clone().find(|id| request.coordinator_turns.contains_key(id))
                .or_else(|| visible.next());
            for id in pending {
                record_missing_chat_result(
                    state, coordinator, id, completed_at, CoordinatorTurn::Settled(false),
                )?;
            }
            let Some(prompt_id) = prompt_id else { return Ok(()) };
            let superseded = superseded_internal_report(state, coordinator, prompt_id);
            let origin = recovery_origin(state, coordinator, prompt_id);
            let parent = origin.unwrap_or(prompt_id);
            let Some(prompt) = state.chat_prompts.iter().find(|row| row.id == parent) else {
                return Ok(());
            };
            let Some(request_id) = prompt.routing.request_id() else {
                return Ok(());
            };
            let Some(request) = state.chat_requests.iter_mut().find(|request| {
                request.id == request_id && request.coordinator_session == Some(coordinator)
            }) else {
                return Ok(());
            };
            if request.status == RequestStatus::Cancelled {
                return Ok(());
            }
            let previous = request.coordinator_turn(prompt_id);
            if matches!(previous, Some(CoordinatorTurn::Settled(_))) {
                return Ok(());
            }
            if previous == Some(CoordinatorTurn::Unconfirmed)
                && request.status == RequestStatus::Failed
                && state
                    .chat_prompts
                    .iter()
                    .rev()
                    .find(|prompt| request.coordinator_turn(prompt.id).is_some())
                    .is_some_and(|prompt| prompt.id == prompt_id)
            {
                set_request_status(request, RequestStatus::Active)?;
            }
            let delegated = request.delegated_prompts.contains(&prompt_id)
                || state.employees.iter().chain(state.retired_employees.iter()).any(|employee| {
                    employee.supervisor_id == coordinator
                        && employee.ticket.as_ref().is_some_and(|ticket| {
                            !ticket.internal_research && ticket.assistant_prompt == Some(prompt_id)
                        })
                });
            let started_plan = state.chat_events.iter().any(|event| {
                event.request_id == request_id
                    && matches!(event.content, EventContent::Planning { coordinator_turn_id, .. }
                        if coordinator_turn_id == turn_id)
            });
            let success = superseded || (success && (origin.is_none() || delegated || started_plan
                || messages.iter().any(|(_, text)| !text.trim().is_empty())));
            for &id in inputs {
                if !request.handoff_turns.contains(&id)
                    && (id == prompt_id || request.coordinator_turns.contains_key(&id))
                {
                    request.set_coordinator_turn(id, CoordinatorTurn::Settled(success));
                }
            }
            let project_id = prompt.project_id;
            // Private recovery turns only publish their final response.
            let messages = if superseded {
                Vec::new()
            } else if !success {
                vec![(turn_id, "The Boss coordinator could not finish this turn.".into())]
            } else if origin.is_some() {
                messages.into_iter().last().filter(|_| !delegated && !started_plan)
                    .into_iter().collect()
            } else {
                messages
            };
            for (id, text) in messages {
                let event = Event {
                    id,
                    request_id,
                    parent_id: Some(parent),
                    task_id: Some(coordinator),
                    project_id,
                    outcome_id: None,
                    created_at: completed_at.saturating_mul(1000),
                    content: if success {
                        EventContent::Answer { text, intent: None }
                    } else {
                        EventContent::Outcome { text, completion: None }
                    },
                };
                insert_event(state, event, viewport)?;
            }
            reconcile_chat_request(state, request_id)
        })
    }

    pub fn record_chat_answer(
        &self,
        report_id: Uuid,
        prompt_id: Uuid,
        employee_id: Uuid,
        finished_at: Option<u64>,
        text: String,
    ) -> anyhow::Result<()> {
        let viewport = self.live_chat_viewport();
        self.update_with_answer(report_id, |state| {
            let Some(prompt) = state
                .chat_prompts
                .iter()
                .find(|prompt| prompt.id == prompt_id)
            else {
                return Ok(());
            };
            let Some(request_id) = prompt.routing.request_id() else {
                return Ok(());
            };
            let event = Event {
                id: report_id,
                created_at: finished_at
                    .map(|seconds| seconds.saturating_mul(1000))
                    .unwrap_or(prompt.submitted_at),
                request_id,
                parent_id: Some(prompt_id),
                project_id: prompt.project_id,
                task_id: Some(employee_id),
                outcome_id: None,
                content: EventContent::Answer { text, intent: None },
            };
            insert_event(state, event, viewport)?;
            let request = state
                .chat_requests
                .iter_mut()
                .find(|request| request.id == request_id)
                .context("unknown answer request")?;
            if !request.employees.contains(&employee_id) {
                request.employees.push(employee_id);
            }
            Ok(())
        })
    }
}

fn record_missing_chat_result(
    state: &mut BossState,
    coordinator: Uuid,
    prompt_id: Uuid,
    at: u64,
    result: CoordinatorTurn,
) -> anyhow::Result<()> {
    let Some(request) = state.chat_requests.iter_mut().find(|request| {
        request.coordinator_session == Some(coordinator)
            && request.coordinator_turn(prompt_id) == Some(CoordinatorTurn::Pending)
    }) else {
        return Ok(());
    };
    if request.status == RequestStatus::Cancelled {
        return Ok(());
    }
    let message = match (request.handoff_turns.contains(&prompt_id), result) {
        (true, CoordinatorTurn::Unconfirmed) => {
            "The assignment is complete. Boss couldn’t confirm whether the follow-up finished."
        }
        (true, _) => "The assignment is complete. Boss couldn’t finish the follow-up.",
        (false, CoordinatorTurn::Unconfirmed) => {
            "Boss Chat could not confirm a result for this turn. Check any work it started before submitting a new request."
        }
        (false, _) => "Boss Chat could not start the coordinator. The prompt was not sent. Submit it again to retry.",
    };
    request.set_coordinator_turn(prompt_id, result);
    let request_id = request.id;
    let event = Event {
        id: Uuid::new_v4(),
        request_id,
        parent_id: Some(request.recovery_prompts.get(&prompt_id).copied().unwrap_or(prompt_id)),
        task_id: Some(coordinator),
        project_id: request.project_id,
        outcome_id: None,
        created_at: at.saturating_mul(1000),
        content: EventContent::Outcome {
            completion: None,
            text: message.into(),
        },
    };
    insert_event(state, event, None)?;
    reconcile_chat_request(state, request_id)
}

fn new_chat_request(id: Uuid, project_id: Option<Uuid>, session: Option<Uuid>) -> Request {
    Request {
        id,
        project_id,
        version: 0,
        status: if session.is_some() {
            RequestStatus::Active
        } else {
            RequestStatus::Received
        },
        boss_sessions: session.into_iter().collect(),
        coordinator_session: None,
        recovery_prompts: Default::default(),
        internal_reports: Default::default(),
        handoff_turns: Default::default(),
        coordinator_turns: Default::default(),
        resumed_prompts: Default::default(),
        delegated_prompts: Default::default(),
        planning_sessions: Vec::new(),
        unconfirmed_turns: Default::default(),
        current_employees_from: 0,
        employees: Vec::new(),
    }
}

fn mark_chat_employees_cancelled(request: &Request, employees: &mut [BossEmployee]) {
    for employee in employees {
        if request.employees.contains(&employee.session_id) && !employee.expired() {
            employee.cancelled = true;
        }
    }
}

fn set_request_status(request: &mut Request, status: RequestStatus) -> anyhow::Result<()> {
    update_request_status(request, status, false)
}

fn update_request_status(
    request: &mut Request,
    status: RequestStatus,
    ownership_changed: bool,
) -> anyhow::Result<()> {
    if ownership_changed || request.status != status {
        request.version = request
            .version
            .checked_add(1)
            .context("request version exhausted")?;
        request.status = status;
    }
    Ok(())
}

pub(crate) fn reconcile_chat_employee(state: &mut BossState, employee: Uuid) -> anyhow::Result<()> {
    let Some(request) = state
        .chat_requests
        .iter()
        .find(|request| request.employees.contains(&employee))
    else {
        return Ok(());
    };
    reconcile_chat_request(state, request.id)
}

pub(crate) fn reconcile_chat_outcome(state: &mut BossState, outcome: Uuid) -> anyhow::Result<()> {
    // The resolution itself is the receipt. A queued prompt may still be
    // waiting, or the coordinator may be midway through its private turn.
    if let Some(entry) = state.outcomes.iter().find(|entry| entry.id == outcome) {
        for handoff in entry.handoffs.iter().filter(|h| entry.terminal() || !h.pending()) {
            if let Some(request) = state.chat_requests.iter_mut().find(|request| {
                request.handoff_turns.contains(&handoff.id)
                    && request.coordinator_turn(handoff.id) == Some(CoordinatorTurn::Pending)
            }) {
                request.set_coordinator_turn(handoff.id, CoordinatorTurn::Settled(true));
            }
        }
    }
    let employees: std::collections::HashSet<_> = state
        .employees
        .iter()
        .chain(state.retired_employees.iter())
        .filter(|employee| {
            employee
                .assignment
                .as_ref()
                .is_some_and(|link| link.outcome_id == outcome)
        })
        .map(|employee| employee.session_id)
        .collect();
    let requests: Vec<_> = state
        .chat_requests
        .iter()
        .filter(|request| {
            request
                .employees
                .iter()
                .any(|employee| employees.contains(employee))
        })
        .map(|request| request.id)
        .collect();
    for request in requests {
        reconcile_chat_request(state, request)?;
    }
    Ok(())
}

/// Only a direct assignment on a human request owes a chat result or
/// follow-up. Submission receipts survive Clear, unlike visible messages.
pub(crate) fn chat_assignment_request(state: &BossState, employee: &BossEmployee) -> Option<usize> {
    if employee.cancelled || state.chains.iter().flat_map(|chain| &chain.steps)
        .flat_map(|step| &step.attempts)
        .any(|attempt| attempt.employee_id == Some(employee.session_id))
    {
        return None;
    }
    state.chat_requests.iter().position(|request| {
        request.coordinator_session == Some(employee.supervisor_id)
            && human_assignment_request(state, request, employee.session_id)
    })
}

fn human_assignment_request(state: &BossState, request: &Request, employee: Uuid) -> bool {
    request.status != RequestStatus::Cancelled
        && request.employees.get(request.current_employees_from..)
            .is_some_and(|current| current.contains(&employee))
        && (state.chat_submissions.iter().any(|input| {
            input.id == request.id || request.coordinator_turns.contains_key(&input.id)
        }) || state.chat_prompts.iter().any(|prompt| matches!(prompt.routing,
            Routing::Classified { request_id, intent: Intent::Request | Intent::Question | Intent::FollowUp | Intent::Decision }
                if request_id == request.id)))
}

/// Keep the request live until Boss acts on this assignment. The handoff
/// ID is separate from the public result ID and stable across redelivery.
pub(crate) fn reserve_chat_handoff(state: &mut BossState, employee: &BossEmployee, handoff_id: Uuid) {
    let Some(index) = chat_assignment_request(state, employee) else { return };
    let request = &mut state.chat_requests[index];
    if matches!(request.status, RequestStatus::Active | RequestStatus::Blocked)
        && request.handoff_turns.insert(handoff_id)
    {
        request.recovery_prompts.insert(handoff_id, request.id);
        request.set_coordinator_turn(handoff_id, CoordinatorTurn::Pending);
    }
}

/// Reserve a turn in the same transaction as expiry. Otherwise the last
/// failed employee can close the request before its report is delivered.
pub(crate) fn reserve_chat_recovery(state: &mut BossState, employee: &BossEmployee, launch: bool) {
    use waku_protocol::boss::ExpiryCause;
    let Some(expiry) = &employee.expiry else { return };
    let Some(id) = expiry.completion_report_id else { return };
    if let Some(ticket) = employee.ticket.as_ref().filter(|ticket| ticket.internal_research) {
        let Some(origin) = ticket.assistant_prompt else { return };
        let Some(request) = state.chat_requests.iter_mut().find(|request| {
            request.coordinator_session == Some(employee.supervisor_id)
                && matches!(request.status, RequestStatus::Active | RequestStatus::Blocked)
                && request.employees.get(request.current_employees_from..)
                    .is_some_and(|current| current.contains(&employee.session_id))
        }) else { return };
        if is_latest_request_input(&state.chat_prompts, request, origin)
        {
            request.internal_reports.insert(id);
            request.recovery_prompts.insert(id, origin);
            request.set_coordinator_turn(id, CoordinatorTurn::Pending);
        }
        return;
    }
    if expiry.cause != ExpiryCause::Failed || employee.cancelled
        || expiry.pending_question.is_some() || (!launch && employee.blocker.is_some())
        || state.chains.iter().flat_map(|chain| &chain.steps).flat_map(|step| &step.attempts)
            .any(|attempt| attempt.employee_id == Some(employee.session_id))
        || employee.assignment.as_ref().is_some_and(|link| state.outcomes.iter()
            .any(|outcome| outcome.id == link.outcome_id && outcome.terminal()))
    {
        return;
    }
    let Some(request) = state.chat_requests.iter_mut().find(|request| {
        request.coordinator_session == Some(employee.supervisor_id)
            && matches!(request.status, RequestStatus::Active | RequestStatus::Blocked)
            && request.employees.get(request.current_employees_from..)
                .is_some_and(|current| current.contains(&employee.session_id))
    }) else { return };
    // Bound the whole request even if each retry creates a fresh employee.
    if request.recovery_prompts.keys().filter(|id| {
        !request.internal_reports.contains(id) && !request.handoff_turns.contains(id)
    }).count() >= 2 {
        return;
    }
    let origin = employee.ticket.as_ref().and_then(|ticket| ticket.assistant_prompt)
        .unwrap_or(request.id);
    request.recovery_prompts.insert(id, origin);
    request.set_coordinator_turn(id, CoordinatorTurn::Pending);
}

pub(crate) fn waiting_for_local_approval(employee: &BossEmployee) -> bool {
    employee.lifecycle() == waku_protocol::boss::EmployeeLifecycle::Queued
        && employee.ticket.as_ref().is_some_and(|ticket| ticket.local_write_approved == Some(false))
}

fn reconcile_chat_request(state: &mut BossState, id: Uuid) -> anyhow::Result<()> {
    let Some(request) = state
        .chat_requests
        .iter_mut()
        .find(|request| request.id == id)
    else {
        return Ok(());
    };
    if !matches!(
        request.status,
        RequestStatus::Active | RequestStatus::Blocked
    ) {
        return Ok(());
    }

    let mut blocked = false;
    let mut running = false;
    let mut failed = request.handoff_turns.iter().any(|&id| {
        request.recovery_prompts.contains_key(&id)
            && matches!(request.coordinator_turn(id),
                Some(CoordinatorTurn::Unconfirmed | CoordinatorTurn::Settled(false)))
    });
    let current = request
        .employees
        .get(request.current_employees_from..)
        .unwrap_or_default();
    for employee in state
        .employees
        .iter()
        .chain(state.retired_employees.iter())
        .filter(|employee| current.contains(&employee.session_id))
    {
        if employee.cancelled {
            continue;
        }
        running |= !employee.expired();
        let outcome = employee.assignment.as_ref().and_then(|link| {
            state
                .outcomes
                .iter()
                .find(|outcome| outcome.id == link.outcome_id)
        });
        if let Some(outcome) = outcome
            && outcome.terminal()
        {
            failed |= outcome.state == waku_protocol::boss::OutcomeState::Cancelled;
            continue;
        }
        // Pending recovery owns this failure. A successful coordinator turn
        // supersedes it without hiding failures from sibling assignments.
        if let Some(id) = employee.expiry.as_ref().and_then(|expiry| expiry.completion_report_id)
            && request.recovery_prompts.contains_key(&id)
        {
            failed |= !matches!(request.coordinator_turn(id),
                Some(CoordinatorTurn::Pending | CoordinatorTurn::Settled(true)));
            continue;
        }
        blocked |= waiting_for_local_approval(employee)
            || employee.blocker.is_some()
            || employee
                .expiry
                .as_ref()
                .is_some_and(|expiry| expiry.pending_question.is_some());
        running |= outcome.is_some_and(|outcome| {
            // Reserved turns already track follow-up success and failure.
            outcome.completion_conflict.is_some() || outcome.pending_handoffs().any(|handoff| {
                handoff.assignment == employee.session_id && !request.handoff_turns.contains(&handoff.id)
            })
        });
        failed |= employee
            .expiry
            .as_ref()
            .is_some_and(|expiry| expiry.reports());
    }
    let coordinator_pending = request.coordinator_session.is_some()
        && (request.coordinator_turns.is_empty()
            || request
                .coordinator_turn_states()
                .any(|turn| turn == CoordinatorTurn::Pending));
    let last_turn = state.chat_prompts.iter().rev().find_map(|prompt| {
        match request.coordinator_turn(prompt.id)? {
            CoordinatorTurn::Pending => None,
            CoordinatorTurn::Unconfirmed => Some(false),
            CoordinatorTurn::Settled(success) => Some(success),
        }
    });
    let status = if blocked {
        RequestStatus::Blocked
    } else if running || coordinator_pending || (current.is_empty() && last_turn.is_none()) {
        RequestStatus::Active
    } else if failed || last_turn == Some(false) {
        RequestStatus::Failed
    } else {
        RequestStatus::Completed
    };
    set_request_status(request, status)
}

pub(crate) fn attach_employee(
    state: &mut BossState,
    prompt_id: Option<Uuid>,
    employee: &BossEmployee,
    project: Option<Uuid>,
) {
    let from_prompt = prompt_id.and_then(|id| {
        state
            .chat_prompts
            .iter()
            .find(|prompt| prompt.id == id)
            .and_then(|prompt| prompt.routing.request_id())
    });
    let request = state.chat_requests.iter_mut().find(|request| {
        from_prompt == Some(request.id)
            || (from_prompt.is_none()
                && (request.coordinator_session == Some(employee.supervisor_id)
                    || request.employees.contains(&employee.supervisor_id)))
    });
    if let Some(request) =
        request.filter(|request| !request.employees.contains(&employee.session_id))
    {
        if request.project_id.is_none() {
            request.project_id = project;
        }
        request.employees.push(employee.session_id);
        if let Some(prompt_id) = prompt_id
            && !employee.ticket.as_ref().is_some_and(|ticket| ticket.internal_research)
        {
            request.delegated_prompts.insert(prompt_id);
        }
    }
}

pub(crate) fn record_employee_event(
    state: &mut BossState,
    employee_id: Uuid,
    event_id: Uuid,
    created_at: u64,
    content: EventContent,
    viewport: Option<ChatViewport>,
) -> anyhow::Result<bool> {
    let Some(request) = state
        .chat_requests
        .iter()
        .find(|request| {
            request.employees.contains(&employee_id)
                || (matches!(content, EventContent::Deliverable { .. })
                    && request.planning_sessions.contains(&employee_id))
        })
    else {
        return Ok(false);
    };
    let outcome_id = state
        .employees
        .iter()
        .chain(state.retired_employees.iter())
        .find(|employee| employee.session_id == employee_id)
        .and_then(|employee| employee.assignment.as_ref())
        .map(|assignment| assignment.outcome_id);
    let event = Event {
        id: event_id,
        created_at,
        request_id: request.id,
        parent_id: Some(request.id),
        project_id: request.project_id,
        task_id: Some(employee_id),
        outcome_id,
        content,
    };
    insert_event(state, event, viewport)?;
    Ok(true)
}

fn unread_outcome_deliverable<'a>(
    state: &'a BossState,
    employee: Uuid,
    outcome_id: Uuid,
    viewport: Option<ChatViewport>,
) -> Option<&'a Event> {
    let outcome = state.outcomes.iter().find(|outcome| {
        outcome.finishing_assignment == Some(employee)
            && outcome.state == waku_protocol::boss::OutcomeState::Completed
            && outcome.id == outcome_id
    })?;
    let rows = &state.chat_appearances;
    let first_unread = match state.chat_read_position {
        Some(position) => {
            let unread = position.first_unread?;
            original_appearance_index(rows, unread)?
        }
        None => 0,
    };
    let below_fold = viewport.and_then(|viewport| {
        rows.iter().position(|row| row.id == viewport.last).map(|index| index + 1)
    }).unwrap_or_default();
    rows[first_unread.max(below_fold)..].iter()
        .filter(|row| !row.repeated_context)
        .filter_map(|row| state.chat_events.iter().find(|event| event.id == row.event_id))
        .find(|event| {
            event.task_id == Some(employee)
                && event.outcome_id == Some(outcome.id)
                && matches!(event.content, EventContent::Deliverable { deliverable_id }
                    if state.deliverables.iter().any(|artifact| artifact.id == deliverable_id))
        })
}

// The control or recovery receipt survives Clear, but its parent and the
// resulting row belong to the generation in which the prompt was visible.
fn insert_intake_outcome(state: &mut BossState, event: Event, prompt_id: Uuid) -> anyhow::Result<()> {
    if state.chat_appearances.iter().any(|row| row.event_id == prompt_id) {
        insert_event(state, event, None)
    } else {
        state.chat_events.push(event);
        Ok(())
    }
}

fn insert_event(
    state: &mut waku_protocol::boss::BossState,
    mut event: Event,
    viewport: Option<ChatViewport>,
) -> anyhow::Result<()> {
    if let Some(existing) = state.chat_events.iter().find(|row| row.id == event.id) {
        // Replayed completions predate the asynchronous label.
        if let (EventContent::Answer { intent, .. }, EventContent::Answer { intent: saved, .. }) =
            (&mut event.content, &existing.content)
        {
            *intent = *saved;
        }
        ensure!(existing == &event, "Boss Chat event ID already used");
        return Ok(());
    }
    ensure!(
        state
            .chat_requests
            .iter()
            .any(|row| row.id == event.request_id),
        "unknown event request"
    );
    if let Some(parent_id) = event.parent_id {
        ensure!(
            state.chat_events.iter().any(|row| row.id == parent_id)
                || state.chat_prompts.iter().any(|row| row.id == parent_id),
            "unknown parent event"
        );
    }
    ensure!(
        !state
            .chat_prompts
            .iter()
            .any(|prompt| prompt.id == event.id),
        "Boss Chat event ID already used"
    );
    state.chat_timeline.events.insert(event.id);
    // The first streamed text already reserved the row, including any quotes.
    // Settlement publishes its contents without consulting a newer viewport.
    let priority = match original_appearance_index(&state.chat_appearances, event.id) {
        Some(index) => {
            let row = &state.chat_appearances[index];
            row.priority_after.is_some() || row.priority_before.is_some()
        }
        None => place_event(state, &event, viewport),
    };
    if !priority
        && viewport.is_none()
        && let Some(position) = &mut state.chat_read_position
        && position.first_unread.is_none()
    {
        position.first_unread = Some(event.id);
    }
    state.chat_events.push(event);
    Ok(())
}

fn original_appearance(event_id: Uuid) -> Appearance {
    Appearance {
        id: event_id,
        event_id,
        group_id: event_id,
        repeated_context: false,
        priority_after: None,
        priority_before: None,
    }
}

fn original_appearance_index(rows: &[Appearance], event_id: Uuid) -> Option<usize> {
    rows.iter()
        .position(|row| !row.repeated_context && row.event_id == event_id)
}

fn group_end(rows: &[Appearance], index: usize) -> usize {
    let group = rows[index].group_id;
    // Older transcripts may have replies interleaved with a context group.
    rows.iter()
        .rposition(|row| row.group_id == group)
        .map_or(index + 1, |last| last + 1)
}

fn priority_group_end(rows: &[Appearance], prompts: &[Prompt], index: usize) -> usize {
    let mut context = index;
    // A reply has its own group, but priority arrivals must still follow the
    // repeated exchange if that reply is the last row visible on screen.
    while let Some(parent) = prompts.iter()
        .find(|prompt| prompt.id == rows[context].id)
        .and_then(|prompt| prompt.reply_appearance)
        .and_then(|appearance| rows[..context].iter().rposition(|row| row.id == appearance))
    {
        context = parent;
        if rows[context].repeated_context {
            break;
        }
    }
    if rows[context].repeated_context {
        group_end(rows, context).max(index + 1)
    } else {
        group_end(rows, index)
    }
}

pub(crate) fn place_event(
    state: &mut waku_protocol::boss::BossState,
    event: &Event,
    viewport: Option<ChatViewport>,
) -> bool {
    let saved = viewport.is_none().then_some(state.chat_read_position).flatten();
    let rows = &mut state.chat_appearances;
    let visible = viewport.and_then(|viewport| {
        let first = rows.iter().position(|row| row.id == viewport.first)?;
        // A following reader can be a frame behind a burst of arrivals.
        let last = if viewport.at_tail {
            rows.len() - 1
        } else {
            rows.iter().position(|row| row.id == viewport.last)?
        };
        (first <= last).then_some((first, last))
    });
    let question = if matches!(event.content, EventContent::Answer { .. } | EventContent::Planning { .. }) {
        event
            .parent_id
            .and_then(|id| state.chat_prompts.iter().find(|prompt| prompt.id == id))
    } else {
        None
    };
    let question_row = question.and_then(|prompt| rows.iter().position(|row| row.id == prompt.id));
    let proposal_anchor = event.content.is_proposal().then(|| {
        let request_rows: std::collections::HashSet<_> = state.chat_events.iter()
            .filter(|update| update.request_id == event.request_id)
            .map(|update| update.id)
            .chain(state.chat_prompts.iter()
                .filter(|prompt| prompt.routing.request_id() == Some(event.request_id))
                .map(|prompt| prompt.id))
            .chain([event.request_id])
            .chain(event.parent_id)
            .collect();
        rows.iter().rposition(|row| !row.repeated_context && request_rows.contains(&row.event_id))
    }).flatten();
    let unread_boundary = saved.and_then(|position| {
        let unread = position.first_unread?;
        // The read position names an event, even when its original appearance
        // belongs to a question or is preceded by repeated context.
        let original = original_appearance_index(rows, unread)?;
        let group = rows[original].group_id;
        rows.iter().position(|row| row.group_id == group)
    });
    let attention_boundary = visible.map(|(first, _)| first).or(unread_boundary)
        .or_else(|| saved.map(|_| rows.len()));
    let late = matches!((question_row, attention_boundary), (Some(question), Some(first)) if question < first);
    let urgent = matches!(event.content, EventContent::Blocker { urgent: true, .. });
    let mut appearance = original_appearance(event.id);

    // Keep a visible question's answer below the entire reading window.
    // Questions further down can still collect answers in their own group.
    let in_view = matches!((question_row, visible), (Some(q), Some((first, last))) if (first..=last).contains(&q));
    let priority = if late || urgent || in_view {
        if let Some((_, last)) = visible {
            let boundary = priority_group_end(rows, &state.chat_prompts, last);
            let tail = &rows[boundary - 1];
            let anchor = tail.priority_after.unwrap_or(tail.id);
            appearance.priority_after = Some(anchor);
            Some(boundary + rows[boundary..].iter()
                .take_while(|row| row.priority_after == Some(anchor)).count())
        } else if let Some(boundary) = unread_boundary {
            appearance.priority_before = Some(rows[boundary].id);
            Some(boundary)
        } else {
            saved.map(|_| {
                appearance.priority_after = rows.last().map(|row| row.id);
                rows.len()
            })
        }
    } else {
        None
    };
    if let Some(boundary) = priority {
        let position = proposal_anchor.map_or(boundary, |anchor| boundary.max(group_end(rows, anchor)));
        // The request can extend beyond the usual priority insertion point.
        if position > boundary {
            appearance.priority_before = None;
            appearance.priority_after = Some(rows[position - 1].id);
        }
        let mut group = Vec::new();
        let separated = viewport.is_some_and(|v| v.at_tail)
            && question_row.is_some_and(|q| rows[q + 1..position].iter().any(|row| {
                !row.repeated_context && state.chat_timeline.messages.contains_key(&row.id)
            }));
        if let Some(question) = question.filter(|_| late || separated) {
            for event_id in question.reply_to.into_iter().chain([question.id]) {
                group.push(Appearance {
                    id: Uuid::new_v4(),
                    event_id,
                    group_id: event.id,
                    repeated_context: true,
                    priority_after: appearance.priority_after,
                    priority_before: appearance.priority_before,
                });
            }
        }
        group.push(appearance);
        rows.splice(position..position, group);
    } else if let Some(anchor) = proposal_anchor {
        let floor = visible.map_or(0, |(_, last)| priority_group_end(rows, &state.chat_prompts, last));
        rows.insert(group_end(rows, anchor).max(floor), appearance);
    } else if let Some(question) = question_row {
        // Keep earlier answers to this question together.
        let position = group_end(rows, question);
        appearance.group_id = rows[question].group_id;
        appearance.priority_after = rows[question].priority_after;
        appearance.priority_before = rows[question].priority_before;
        rows.insert(position, appearance);
    } else {
        rows.push(appearance);
    }
    priority.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use waku_protocol::boss_chat::EventContent;

    #[test]
    fn boss_chat_places_proposals_after_request_updates() {
        let request = Uuid::new_v4();
        let event = |request_id, content| Event {
            id: Uuid::new_v4(),
            request_id,
            parent_id: Some(request_id),
            created_at: 1,
            project_id: None,
            task_id: None,
            outcome_id: None,
            content,
        };
        let update = event(request, EventContent::Outcome { completion: None, text: "Investigation complete".into() });
        let other = Uuid::new_v4();
        let proposal = event(request, EventContent::Answer {
            text: "## Proposal\nApply the fix.".into(),
            intent: None,
        });
        let mut state = BossService::disabled(Default::default()).document();
        state.chat_prompts.push(Prompt {
            id: request,
            text: "Investigate".into(),
            submitted_at: 1,
            project_id: None,
            reply_to: None,
            reply_appearance: None,
            reply_excerpt: None,
            routing: Routing::Pending,
        });
        state.chat_events.push(update.clone());
        state.chat_appearances = [request, update.id, other].map(original_appearance).to_vec();

        place_event(&mut state, &proposal, None);

        assert_eq!(
            state.chat_appearances.iter().map(|row| row.event_id).collect::<Vec<_>>(),
            [request, update.id, proposal.id, other],
        );
    }

    #[test]
    fn boss_chat_handoff_needs_boss_and_only_explicit_resolution_succeeds() {
        use waku_protocol::boss::{AssignmentFinish, EmployeeGoal, ExpiryCause, HandoffDecision};

        for resolve in [true, false] {
            let request = Uuid::new_v4();
            let root = std::env::temp_dir().join(format!("boss-chat-handoff-{request}"));
            let database = root.join("boss.sqlite");
            let service = BossService::open_database(root.clone(), database.clone()).unwrap();
            let coordinator = Uuid::new_v4();
            service.set_session_id(coordinator).unwrap();
            service.seed_chat_request(Prompt {
                id: request,
                text: "Promote the build".into(),
                submitted_at: 1,
                project_id: None,
                reply_to: None,
                reply_appearance: None,
                reply_excerpt: None,
                routing: Routing::Pending,
            }, coordinator).unwrap();
            service.prepare_chat_coordinator_turn(request, coordinator, request, Intent::Request).unwrap();
            let outcome = service.create_outcome(None, "Ship the release", "").unwrap();
            let mut employee = service.prepare_employee(
                coordinator, Some(service.document().personas[0].id), "Promotion".into(),
                None, false, EmployeeGoal::Actor, None,
            ).unwrap();
            employee.assignment = service.assignment_admission(
                Some(outcome.id), None, false, Some("Report the promotion".into()), vec![], None,
            ).unwrap();
            let session = employee.session_id;
            service.add_employee(employee.clone()).unwrap();
            service.update(|state| {
                attach_employee(state, Some(request), &employee, None);
                Ok(())
            }).unwrap();
            service.settle_chat_coordinator_turn(coordinator, Uuid::new_v4(), request, 1, true, None).unwrap();
            service.clear_chat().unwrap();
            service.begin_finishing(session, false, false, ExpiryCause::Finished).unwrap();
            let AssignmentFinish::Handoff { id, .. } = service.complete_expiry(session, None).unwrap().assignment
                else { panic!("expected an assignment handoff") };
            assert!(service.document().chat_requests[0].following_up());
            assert_eq!(service.chat_handoff_target(id), Some(coordinator));
            let report = Uuid::new_v4();
            let detail = "Promotion verified. The subscriber test remains open.";
            if resolve {
                // A pre-upgrade handoff has no turn receipt and incorrectly
                // advertises a human decision. Recover it once at startup.
                service.update(|state| {
                    let row = &mut state.chat_requests[0];
                    row.handoff_turns.clear();
                    row.coordinator_turns.remove(&id);
                    row.recovery_prompts.remove(&id);
                    row.status = RequestStatus::Blocked;
                    Ok(())
                }).unwrap();
            } else {
                service.record_chat_assignment_completion(session, report, employee.expired_at, detail.into()).unwrap();
            }
            drop(service);
            let service = BossService::open_database(root.clone(), database).unwrap();
            service.reserve_outstanding_chat_handoffs().unwrap();
            assert!(service.document().chat_requests[0].following_up());
            assert_eq!(service.chat_handoff_target(id), Some(coordinator));
            if !resolve {
                // Delivery retried after publication but before acknowledgement.
                service.record_chat_assignment_completion(session, report, employee.expired_at, detail.into()).unwrap();
                assert_eq!(service.document().chat_appearances.iter()
                    .filter(|appearance| appearance.event_id == report).count(), 1);
            }
            let status = Uuid::new_v4();
            service.register_chat_prompt(Prompt {
                id: status,
                text: "Any update?".into(),
                routing: Routing::Pending,
                ..service.document().chat_prompts[0].clone()
            }).unwrap();
            service.route_chat_prompt(status, Routing::Classified {
                request_id: request, intent: Intent::Status,
            }).unwrap();
            let update = service.record_chat_control(status, request, Intent::Status).unwrap();
            assert!(matches!(&update.content, EventContent::Outcome { text, completion: None }
                if text.contains("Boss is following up") && text.contains(detail) == !resolve));
            if resolve {
                service.resolve_handoff(None, outcome.id, id, HandoffDecision::Dismiss).unwrap();
            }
            let turn = Uuid::new_v4();
            for _ in 0..2 {
                service.settle_chat_coordinator_turn(
                    coordinator, turn, id, 2, true, Some("Repeating the promotion result".into()),
                ).unwrap();
                service.reserve_outstanding_chat_handoffs().unwrap();
            }
            assert_eq!(service.chat_handoff_target(id), None);
            let state = service.document();
            let row = &state.chat_requests[0];
            assert_eq!(row.coordinator_turn(id), Some(CoordinatorTurn::Settled(resolve)));
            assert!(!state.outcomes[0].terminal());
            if resolve {
                assert_eq!(row.status, RequestStatus::Completed);
                assert_eq!(state.chat_events, [update]);
            } else {
                assert_eq!(row.status, RequestStatus::Failed);
                assert_eq!(state.chat_events.len(), 3);
                assert_eq!(state.chat_events.iter().filter(|e| e.is_assignment_result()).count(), 1);
                assert!(matches!(&state.chat_events[2].content, EventContent::Outcome { text, .. }
                    if text.contains("couldn’t finish the follow-up")));
            }
            drop(service);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn planning_work_preserves_the_launch_turn_messages() {
        let request = Uuid::new_v4();
        let root = std::env::temp_dir().join(format!("boss-chat-planning-{request}"));
        let service = BossService::open_database(root.clone(), root.join("boss.sqlite")).unwrap();
        let coordinator = Uuid::new_v4();
        let submit = |id, text: &str, intent| {
            service.register_chat_prompt(Prompt {
                id,
                text: text.into(),
                submitted_at: 1,
                project_id: None,
                reply_to: None,
                reply_appearance: None,
                reply_excerpt: None,
                routing: Routing::Pending,
            }).unwrap();
            service.route_chat_prompt(id, Routing::Classified { request_id: request, intent }).unwrap();
        };
        submit(request, "Plan the new onboarding", Intent::Request);
        service.bind_chat_coordinator(request, coordinator, None).unwrap();
        assert!(service.prepare_chat_coordinator_turn(request, coordinator, request, Intent::Request).unwrap());

        let plan = waku_protocol::boss::BossPlan {
            id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            plan_file: "plans/onboarding.md".into(),
            idea: "Onboarding".into(),
            finalized_at: None,
            items: Vec::new(),
            outcome: None,
            history: Vec::new(),
            approved_revisions: Vec::new(),
        };
        let launch = Uuid::new_v4();
        service.add_plan_from(plan.clone(), Some(coordinator)).unwrap();
        service.record_chat_planning_work(coordinator, launch, &[request], &plan, 2).unwrap();
        service.record_chat_planning_work(coordinator, launch, &[request], &plan, 2).unwrap();
        service.settle_chat_coordinator_turn(
            coordinator, launch, request, 3, true, Some("Planning session opened.".into()),
        ).unwrap();
        let state = service.document();
        assert_eq!(state.chat_requests[0].status, RequestStatus::Completed);
        let [event, answer] = state.chat_events.as_slice() else { panic!("expected planning and answer") };
        assert_eq!(answer.id, launch);
        assert_eq!(event.id, plan.id);
        assert_eq!(event.parent_id, Some(request));
        assert_eq!(event.task_id, Some(plan.session_id));
        assert_eq!(event.content, EventContent::Planning {
            text: plan.idea,
            coordinator_turn_id: launch,
        });

        let follow_up = Uuid::new_v4();
        submit(follow_up, "What should the plan cover?", Intent::FollowUp);
        assert!(service.prepare_chat_coordinator_turn(request, coordinator, follow_up, Intent::FollowUp).unwrap());
        service.settle_chat_coordinator_turn(
            coordinator, Uuid::new_v4(), follow_up, 4, true, Some("Account setup.".into()),
        ).unwrap();
        assert!(service.document().chat_events.iter().any(|event| {
            event.parent_id == Some(follow_up)
                && matches!(&event.content, EventContent::Answer { text, .. } if text == "Account setup.")
        }));
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn boss_chat_request_settles_after_coordinator_and_employee_and_can_reopen() {
        use waku_protocol::boss::{EmployeeExpiry, EmployeeGoal, ExpiryCause};

        let request = Uuid::new_v4();
        let root = std::env::temp_dir().join(format!("boss-chat-lifecycle-{request}"));
        let database = root.join("boss.sqlite");
        let service = BossService::open_database(root.clone(), database.clone()).unwrap();
        let submit = |service: &BossService, id, text: &str, intent| {
            service
                .register_chat_prompt(Prompt {
                    id,
                    text: text.into(),
                    submitted_at: 1,
                    project_id: None,
                    reply_to: None,
                    reply_appearance: None,
                    reply_excerpt: None,
                    routing: Routing::Pending,
                })
                .unwrap();
            service
                .route_chat_prompt(
                    id,
                    Routing::Classified {
                        request_id: request,
                        intent,
                    },
                )
                .unwrap();
        };
        submit(&service, request, "Review the guide", Intent::Request);
        let coordinator = Uuid::new_v4();
        service
            .bind_chat_coordinator(request, coordinator, None)
            .unwrap();
        assert!(
            service
                .prepare_chat_coordinator_turn(request, coordinator, request, Intent::Request)
                .unwrap()
        );
        let employee = service
            .prepare_employee(
                coordinator,
                Some(service.document().personas[0].id),
                "Reviewer".into(),
                None,
                false,
                EmployeeGoal::Assistant,
                None,
            )
            .unwrap();
        service
            .update(|state| {
                attach_employee(state, Some(request), &employee, None);
                state.employees.push(employee.clone());
                Ok(())
            })
            .unwrap();
        service
            .settle_chat_coordinator_turn(
                coordinator, Uuid::new_v4(), request, 2, true, Some("I assigned a reviewer.".into()),
            )
            .unwrap();
        assert_eq!(
            service.chat_coordinator_status(coordinator),
            Some(RequestStatus::Active)
        );

        assert!(matches!(&service.document().chat_events[0].content,
            EventContent::Answer { text, .. } if text == "I assigned a reviewer."));
        assert!(service.document().chat_requests[0].delegated_prompts.contains(&request));

        let id = employee.session_id;
        // Inspecting from the main Boss or rejecting a direction must leave
        // notifications with the originating coordinator.
        let main = Uuid::new_v4();
        service.set_session_id(main).unwrap();
        let target = || {
            let current = service
                .inspect_employee(Some(main), &id.to_string())
                .unwrap();
            assert_eq!(current.supervisor_id, coordinator);
            service.report_target(&current)
        };
        assert_eq!(target(), Some(coordinator));
        assert!(
            service
                .with_employee_direction(Some(main), id, || {
                    Err::<(), _>(anyhow::anyhow!("rejected"))
                })
                .is_err()
        );
        assert_eq!(target(), Some(coordinator));
        service
            .with_employee_direction(Some(main), id, || Ok(()))
            .unwrap();
        assert_eq!(target(), Some(main));
        service
            .with_employee_direction(Some(coordinator), id, || Ok(()))
            .unwrap();
        assert_eq!(target(), Some(coordinator));
        let (_, blocker) = service
            .report_blocker_with_chat(id, "Choose a version".into(), true)
            .unwrap();
        let blocker = blocker.unwrap();
        assert_eq!(
            service.chat_coordinator_status(coordinator),
            Some(RequestStatus::Blocked)
        );
        let decision = Uuid::new_v4();
        let reply = |service: &BossService, id, target| {
            service.register_chat_prompt(Prompt {
                id,
                text: "Use the current version".into(),
                submitted_at: 3,
                project_id: None,
                reply_to: Some(target),
                reply_appearance: Some(target),
                reply_excerpt: None,
                routing: Routing::Pending,
            }).unwrap();
            service.route_chat_prompt(id, Routing::Classified {
                request_id: request, intent: Intent::Decision,
            }).unwrap();
        };
        reply(&service, decision, blocker);
        assert!(!service.accept_chat_blocker_decision(decision, Uuid::new_v4(), id).unwrap());
        assert!(service.accept_chat_blocker_decision(decision, blocker, id).unwrap());
        assert!(!service.accept_chat_blocker_decision(decision, blocker, id).unwrap());
        assert_eq!(
            service.route_chat_prompt(decision, Routing::Pending).unwrap(),
            Routing::Routed { request_id: request },
        );
        service.clear_chat_blocker_after_reply(decision, id).unwrap();
        assert_eq!(
            service.chat_coordinator_status(coordinator),
            Some(RequestStatus::Active)
        );
        let (_, newer) = service
            .report_blocker_with_chat(id, "Choose a version".into(), true)
            .unwrap();
        let newer = newer.unwrap();
        assert_ne!(blocker, newer);
        drop(service);
        let service = BossService::open_database(root.clone(), database.clone()).unwrap();

        let stale_decision = Uuid::new_v4();
        reply(&service, stale_decision, blocker);
        assert!(!service.accept_chat_blocker_decision(stale_decision, blocker, id).unwrap());
        service.clear_chat_blocker_after_reply(stale_decision, id).unwrap();
        service.clear_chat_blocker_after_reply(decision, id).unwrap();
        assert_eq!(service.chat_coordinator_status(coordinator), Some(RequestStatus::Blocked));
        assert_eq!(service.direct_chat_blocker(id, "Choose a version"), Some(newer));

        let current_decision = Uuid::new_v4();
        reply(&service, current_decision, newer);
        assert!(service.accept_chat_blocker_decision(current_decision, newer, id).unwrap());
        service.clear_chat_blocker_after_reply(current_decision, id).unwrap();
        assert_eq!(service.chat_coordinator_status(coordinator), Some(RequestStatus::Active));

        let answer = Uuid::new_v4();
        for _ in 0..2 {
            service.record_chat_answer(
                answer, request, id, Some(3), "The guide is ready.".into(),
            ).unwrap();
        }
        let saved = service.document();
        let answers: Vec<_> = saved.chat_events.iter().filter(|event| {
            matches!(event.content, EventContent::Answer { .. })
        }).collect();
        assert_eq!(answers.len(), 2);
        assert_eq!(answers[1].id, answer);
        assert_eq!(answers[1].task_id, Some(id));
        service
            .complete_expiry(id, Some(EmployeeExpiry::settle(ExpiryCause::Finished)))
            .unwrap();
        assert_eq!(
            service.chat_coordinator_status(coordinator),
            Some(RequestStatus::Completed)
        );
        assert!(
            !service
                .prepare_chat_coordinator_turn(request, coordinator, request, Intent::Request)
                .unwrap()
        );

        let follow_up = Uuid::new_v4();
        submit(&service, follow_up, "Check the revised guide too", Intent::FollowUp);
        assert!(
            service
                .prepare_chat_coordinator_turn(request, coordinator, follow_up, Intent::FollowUp)
                .unwrap()
        );
        assert_eq!(
            service.chat_coordinator_status(coordinator),
            Some(RequestStatus::Active)
        );
        drop(service);

        let reopened = BossService::open_database(root.clone(), database).unwrap();
        assert_eq!(
            reopened.chat_coordinator_status(coordinator),
            Some(RequestStatus::Active)
        );
        reopened
            .settle_chat_coordinator_turn(
                coordinator,
                Uuid::new_v4(),
                follow_up,
                5,
                false,
                Some("Could not finish".into()),
            )
            .unwrap();
        assert_eq!(
            reopened.chat_coordinator_status(coordinator),
            Some(RequestStatus::Failed)
        );
        let saved = reopened.document();
        assert_eq!(saved.chat_requests[0].resumed_prompts, [follow_up].into());
        assert!(saved.chat_requests[0].delegated_prompts.contains(&request));
        assert!(saved.chat_events.iter().any(|event| {
            event.parent_id == Some(follow_up)
                && matches!(&event.content, EventContent::Outcome { text, .. } if text == "The Boss coordinator could not finish this turn.")
        }));
        drop(reopened);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn boss_chat_decision_replay_preserves_the_reply_target() {
        use waku_protocol::boss_chat::ReplyTarget;

        let request = Uuid::new_v4();
        let root = std::env::temp_dir().join(format!("boss-chat-decision-{request}"));
        let database = root.join("boss.sqlite");
        let service = BossService::open_database(root.clone(), database.clone()).unwrap();
        let boss = Uuid::new_v4();
        service.set_session_id(boss).unwrap();
        service.seed_chat_request(Prompt {
            id: request,
            text: "Fix the export".into(),
            submitted_at: 42,
            project_id: None,
            reply_to: None,
            reply_appearance: None,
            reply_excerpt: None,
            routing: Routing::Pending,
        }, boss).unwrap();
        let actor = Uuid::new_v4();
        service.update(|state| {
            state.chat_requests[0].employees.push(actor);
            Ok(())
        }).unwrap();
        let id = Uuid::new_v4();
        let instruction = "Keep the original column order.";
        assert!(service.record_chat_decision(actor, id, instruction).unwrap());
        drop(service);

        let service = BossService::open_database(root.clone(), database).unwrap();
        assert!(service.record_chat_decision(actor, id, instruction).unwrap());
        let state = service.document();
        assert_eq!(state.chat_events.len(), 1);
        assert_eq!(state.chat_events[0].request_id, request);
        assert_eq!(state.chat_events[0].task_id, Some(actor));
        assert_eq!(state.chat_appearances.len(), 2);
        let target = ReplyTarget { event_id: id, appearance_id: id };
        assert_eq!(service.chat_reply_context(target).unwrap(), instruction);
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn boss_chat_live_prompt_stays_bound_across_replay() {
        let id = Uuid::new_v4();
        let root = std::env::temp_dir().join(format!("boss-chat-live-{id}"));
        let service = BossService::open_database(root.clone(), root.join("boss.sqlite")).unwrap();
        let old = Uuid::new_v4();
        service.set_session_id(old).unwrap();
        let prompt = Prompt {
            id,
            text: "Review the result".into(),
            submitted_at: 42,
            project_id: Some(Uuid::new_v4()),
            reply_to: None,
            reply_appearance: None,
            reply_excerpt: None,
            routing: Routing::Pending,
        };
        service
            .seed_chat_request(prompt.clone(), old)
            .unwrap();
        service.seed_chat_request(prompt, old).unwrap();
        let state = service.document();
        assert_eq!(state.chat_prompts.len(), 1);
        assert_eq!(
            state.chat_prompts[0].routing,
            Routing::Routed { request_id: id }
        );
        assert_eq!(state.chat_requests[0].boss_sessions, [old]);
        assert_eq!(state.chat_appearances.len(), 1);
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn boss_chat_approval_requires_a_proposal_and_accepts_it_once() {
        use waku_protocol::boss_chat::APPROVE_PROPOSAL;
        use waku_protocol::model::{Message, MessageRole};

        let root = std::env::temp_dir().join(format!("boss-chat-approval-{}", Uuid::new_v4()));
        let service = BossService::open_database(root.clone(), root.join("boss.sqlite")).unwrap();
        let session = Uuid::new_v4();
        service.set_session_id(session).unwrap();
        let origin = Prompt {
            id: Uuid::new_v4(),
            text: "Investigate the crash".into(),
            submitted_at: 1,
            project_id: None,
            reply_to: None,
            reply_appearance: None,
            reply_excerpt: None,
            routing: Routing::Pending,
        };
        service.seed_chat_request(origin.clone(), session).unwrap();
        let submit = |target, id| {
            let prompt = Prompt {
                id,
                text: APPROVE_PROPOSAL.into(),
                submitted_at: 5_000,
                project_id: None,
                reply_to: Some(target),
                reply_appearance: Some(target),
                reply_excerpt: None,
                routing: Routing::Pending,
            };
            let mut message = Message::new(MessageRole::User, APPROVE_PROPOSAL);
            message.id = id;
            service.accept_chat_submission(prompt, session, message)
        };
        let id = Uuid::new_v4();
        assert!(submit(origin.id, id).is_err());

        let report = Uuid::new_v4();
        let proposal = format!("Findings: {}\n\n## Proposal\nGuard the missing value.", "x".repeat(4_000));
        service.record_chat_answer(report, origin.id, Uuid::new_v4(), Some(2), proposal.clone()).unwrap();
        assert!(service.accepted_chat_submission(id).is_none());
        submit(report, id).unwrap();
        submit(report, id).unwrap();
        assert_eq!(service.accepted_chat_submission(id).unwrap().quote, Some(proposal));
        assert!(submit(report, Uuid::new_v4()).is_err());
        let original = Uuid::new_v4();
        let independent = Uuid::new_v4();
        let author = Uuid::new_v4();
        for proposal_id in [original, independent] {
            service.record_chat_answer(
                proposal_id, origin.id, author, Some(3), "## Proposal\nAdd a guard.".into(),
            ).unwrap();
        }
        let reply = Prompt {
            id: Uuid::new_v4(),
            text: "Revise the guard.".into(),
            reply_to: Some(original),
            reply_appearance: Some(original),
            ..origin.clone()
        };
        service.seed_chat_request(reply.clone(), session).unwrap();
        let revision = Uuid::new_v4();
        service.record_chat_answer(
            revision, reply.id, author, Some(4), "## Proposal\nValidate the input.".into(),
        ).unwrap();
        let state = service.document();
        let event = state.chat_events.iter().find(|event| event.id == revision).unwrap();
        assert_eq!(event.revised_proposal_target(&reply), Some(original));
        let error = submit(original, Uuid::new_v4()).unwrap_err();
        assert!(error.to_string().contains("superseded"));
        submit(independent, Uuid::new_v4()).unwrap();
        submit(revision, Uuid::new_v4()).unwrap();
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn boss_chat_records_one_answer_when_completion_is_replayed() {
        let prompt_id = Uuid::new_v4();
        let root = std::env::temp_dir().join(format!("boss-chat-answer-{prompt_id}"));
        let database = root.join("boss.sqlite");
        let service = BossService::open_database(root.clone(), database.clone()).unwrap();
        let session = Uuid::new_v4();
        let project = Uuid::new_v4();
        let employee = Uuid::new_v4();
        let report = Uuid::new_v4();
        service.set_session_id(session).unwrap();
        service
            .seed_chat_request(
                Prompt {
                    id: prompt_id,
                    text: "Where is the release checklist?".into(),
                    submitted_at: 42,
                    project_id: Some(project),
                    reply_to: None,
                    reply_appearance: None,
                    reply_excerpt: None,
                    routing: Routing::Pending,
                },
                session,
            )
            .unwrap();
        let visible = Uuid::new_v4();
        service
            .seed_chat_request(
                Prompt {
                    id: visible,
                    text: "Another request".into(),
                    submitted_at: 100,
                    project_id: None,
                    reply_to: None,
                    reply_appearance: None,
                    reply_excerpt: None,
                    routing: Routing::Pending,
                },
                session,
            )
            .unwrap();
        service
            .handle(
                None,
                waku_protocol::boss::BossOperation::ChatViewport {
                    viewport: Some(ChatViewport {
                        first: visible,
                        last: visible,
                        at_tail: false,
                        read_position: None,
                    }),
                },
            )
            .unwrap();
        let record = |service: &BossService| {
            service
                .record_chat_answer(report, prompt_id, employee, Some(2), "In RELEASE.md".into())
                .unwrap();
        };
        let (tx, rx) = std::sync::mpsc::sync_channel(2);
        service.set_answer_queue(tx.clone());
        record(&service);
        assert_eq!(rx.try_recv().unwrap(), report);
        service.label_chat_answer(report, AnswerIntent::Findings).unwrap();
        drop(service);

        let service = BossService::open_database(root.clone(), database).unwrap();
        service.set_answer_queue(tx);
        record(&service);
        assert!(rx.try_recv().is_err());
        assert!(service.document().chat_events.iter().any(|event| event.id == report
            && matches!(event.content, EventContent::Answer { intent: Some(AnswerIntent::Findings), .. })));
        let reply = Uuid::new_v4();
        let target = waku_protocol::boss_chat::ReplyTarget {
            event_id: report,
            appearance_id: report,
        };
        assert_eq!(service.chat_reply_context(target).unwrap(), "In RELEASE.md");
        service
            .seed_chat_request(
                Prompt {
                    id: reply,
                    text: "Which section?".into(),
                    submitted_at: 3_000,
                    project_id: Some(project),
                    reply_to: Some(target.event_id),
                    reply_appearance: Some(target.appearance_id),
                    reply_excerpt: None,
                    routing: Routing::Pending,
                },
                session,
            )
            .unwrap();
        let state = service.document();
        assert_eq!(state.chat_requests.len(), 2);
        assert_eq!(state.chat_appearances[1].event_id, visible);
        assert_eq!(state.chat_appearances[2].event_id, prompt_id);
        assert!(state.chat_appearances[2].repeated_context);
        assert_eq!(state.chat_appearances[3].priority_after, Some(visible));
        assert_eq!(state.chat_appearances[4].event_id, reply);
        assert_eq!(state.chat_requests[0].employees, [employee]);
        assert_eq!(state.chat_events.len(), 1);
        let answer = &state.chat_events[0];
        assert_eq!(answer.id, report);
        assert_eq!(answer.parent_id, Some(prompt_id));
        assert_eq!(answer.project_id, Some(project));
        assert_eq!(answer.task_id, Some(employee));
        assert_eq!(state.chat_appearances[3].event_id, report);
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn boss_chat_retry_and_cancel_survive_reopen() {
        let id = Uuid::new_v4();
        let root = std::env::temp_dir().join(format!("boss-chat-{id}"));
        let prompt = Prompt {
            id,
            text: "Check the test results".into(),
            submitted_at: 42,
            project_id: None,
            reply_to: None,
            reply_appearance: None,
            reply_excerpt: None,
            routing: Routing::Pending,
        };
        let service = BossService::open_database(root.clone(), root.join("boss.sqlite")).unwrap();
        service.register_chat_prompt(prompt.clone()).unwrap();
        service
            .route_chat_prompt(
                id,
                Routing::Retry {
                    message: "Timed out".into(),
                },
            )
            .unwrap();
        let cancel = Prompt {
            id: Uuid::from_u128(id.as_u128() ^ 1),
            text: "Cancel".into(),
            ..prompt.clone()
        };
        service.register_chat_prompt(cancel.clone()).unwrap();
        service
            .route_chat_prompt(
                cancel.id,
                Routing::Classified {
                    request_id: id,
                    intent: Intent::Cancel,
                },
            )
            .unwrap();
        let event = service
            .record_chat_control(cancel.id, id, Intent::Cancel)
            .unwrap();
        assert_eq!(event.parent_id, Some(cancel.id));
        assert_eq!(
            event.content,
            EventContent::Outcome {
                completion: None,
                text: "Cancelled this request.".into()
            }
        );
        drop(service);

        let service = BossService::open_database(root.clone(), root.join("boss.sqlite")).unwrap();
        service.register_chat_prompt(prompt).unwrap();
        assert_eq!(
            service
                .record_chat_control(cancel.id, id, Intent::Cancel)
                .unwrap(),
            event
        );
        assert!(
            service
                .record_chat_control(cancel.id, id, Intent::Status)
                .is_err()
        );
        assert!(
            service
                .record_chat_control(cancel.id, cancel.id, Intent::Cancel)
                .is_err()
        );
        assert!(
            service
                .transition_chat_request(id, 0, RequestStatus::Active)
                .is_err()
        );
        assert!(
            service
                .transition_chat_request(id, 1, RequestStatus::Active)
                .is_err()
        );
        let state = service.document();
        assert_eq!(state.chat_requests.len(), 1);
        assert_eq!(state.chat_prompts.len(), 2);
        assert_eq!(
            state.chat_prompts[0].routing,
            Routing::Routed { request_id: id }
        );
        assert_eq!(state.chat_requests[0].status, RequestStatus::Cancelled);
        assert_eq!(state.chat_requests[0].version, 1);
        assert_eq!(state.chat_events, vec![event]);
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn assignment_completion_survives_reopen_and_skips_internal_work() {
        let root = std::env::temp_dir().join(format!("boss-assignment-completion-{}", Uuid::new_v4()));
        let database = root.join("boss.sqlite");
        let service = BossService::open_database(root.clone(), database.clone()).unwrap();
        let user_request = Uuid::new_v4();
        let internal_request = Uuid::new_v4();
        let employee = Uuid::new_v4();
        let internal_employee = Uuid::new_v4();
        let completion = Uuid::new_v4();
        let internal_completion = Uuid::new_v4();
        for (request, worker) in [(user_request, employee), (internal_request, internal_employee)] {
            service.start_background_request(request, "Run checks".into(), Uuid::new_v4(), None).unwrap();
            service.update(|state| {
                state.chat_requests.iter_mut().find(|row| row.id == request).unwrap()
                    .employees.push(worker);
                if request == user_request {
                    state.chat_prompts.iter_mut().find(|row| row.id == request).unwrap()
                        .routing = Routing::Classified { request_id: request, intent: Intent::Request };
                }
                Ok(())
            }).unwrap();
        }
        service.record_chat_assignment_completion(employee, completion, Some(2), "Checks passed".into()).unwrap();
        service.record_chat_assignment_completion(internal_employee, internal_completion, Some(2), "Internal".into()).unwrap();
        drop(service);

        let service = BossService::open_database(root.clone(), database).unwrap();
        service.record_chat_assignment_completion(employee, completion, Some(2), "Checks passed".into()).unwrap();
        let state = service.document();
        assert_eq!(state.chat_events.iter().map(|event| event.id).collect::<Vec<_>>(), vec![completion]);
        assert_eq!(state.chat_appearances.iter().map(|row| row.event_id).collect::<Vec<_>>(), vec![completion]);
        assert_eq!(state.chat_read_position.unwrap().first_unread, Some(completion));
        assert_eq!(state.chat_requests[0].status, RequestStatus::Active);
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn boss_chat_replays_a_legacy_control_result() {
        let id = Uuid::new_v4();
        let root = std::env::temp_dir().join(format!("boss-chat-legacy-control-{id}"));
        let database = root.join("boss.sqlite");
        let service = BossService::open_database(root.clone(), database.clone()).unwrap();
        service
            .register_chat_prompt(Prompt {
                id,
                text: "Status".into(),
                submitted_at: 42,
                project_id: None,
                reply_to: None,
                reply_appearance: None,
                reply_excerpt: None,
                routing: Routing::Pending,
            })
            .unwrap();
        service
            .route_chat_prompt(
                id,
                Routing::Classified {
                    request_id: id,
                    intent: Intent::Status,
                },
            )
            .unwrap();
        let event = Event {
            id: Uuid::from_u128(id.as_u128() ^ 1),
            request_id: id,
            created_at: 43,
            parent_id: Some(id),
            project_id: None,
            task_id: None,
            outcome_id: None,
            content: EventContent::Outcome {
                completion: None,
                text: "This request is waiting to start.".into(),
            },
        };
        service.record_chat_event(event.clone()).unwrap();
        drop(service);

        let service = BossService::open_database(root.clone(), database).unwrap();
        assert_eq!(
            service.record_chat_control(id, id, Intent::Status).unwrap(),
            event
        );
        assert_eq!(service.document().chat_events, vec![event]);
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn boss_chat_places_closed_priority_results_at_the_saved_unread_boundary() {
        let request_id = Uuid::new_v4();
        let root = std::env::temp_dir().join(format!("boss-chat-closed-{request_id}"));
        let database = root.join("boss.sqlite");
        let service = BossService::open_database(root.clone(), database.clone()).unwrap();
        service.register_chat_prompt(Prompt {
            id: request_id,
            text: "What happened?".into(),
            submitted_at: 1,
            project_id: None,
            reply_to: None,
            reply_appearance: None,
            reply_excerpt: None,
            routing: Routing::Pending,
        }).unwrap();
        let event = |parent_id, content| Event {
            id: Uuid::new_v4(),
            request_id,
            parent_id,
            created_at: 2,
            project_id: None,
            task_id: None,
            outcome_id: None,
            content,
        };
        let backlog = event(None, EventContent::Outcome { completion: None, text: "Other work settled".into() });
        service.record_chat_event(backlog.clone()).unwrap();
        let viewport = ChatViewport {
            first: request_id,
            last: request_id,
            at_tail: false,
            read_position: Some(waku_protocol::boss_chat::ChatReadPosition {
                first_unread: Some(backlog.id),
            }),
        };
        let previous = std::sync::Arc::new(());
        let current = std::sync::Arc::new(());
        service.set_chat_viewport(None, Some(viewport), Some(std::sync::Arc::downgrade(&previous))).unwrap();
        service.set_chat_viewport(None, Some(viewport), Some(std::sync::Arc::downgrade(&current))).unwrap();
        service.set_chat_viewport(None, None, Some(std::sync::Arc::downgrade(&previous))).unwrap();
        assert_eq!(service.live_chat_viewport(), Some(viewport));
        let expired = std::sync::Arc::downgrade(&current);
        drop(current);
        assert_eq!(service.live_chat_viewport(), None);
        service.set_chat_viewport(None, Some(viewport), Some(expired)).unwrap();
        assert_eq!(service.live_chat_viewport(), None);
        drop(service);

        let service = BossService::open_database(root.clone(), database).unwrap();
        let answer = event(Some(request_id), EventContent::Answer { intent: None, text: "Done".into() });
        let blocker = event(None, EventContent::Blocker {
            text: "Choose a branch".into(), urgent: true,
        });
        service.record_chat_event(answer.clone()).unwrap();
        service.record_chat_event(blocker.clone()).unwrap();
        let rows = service.document().chat_appearances;
        assert_eq!(rows.iter().map(|row| row.event_id).collect::<Vec<_>>(),
            [request_id, request_id, answer.id, blocker.id, backlog.id]);
        assert!(rows[1].repeated_context);
        assert!(rows[1..4].iter().all(|row| row.priority_before == Some(backlog.id)));
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn boss_chat_places_closed_blockers_before_the_unread_answer_group() {
        let prompt_id = Uuid::new_v4();
        let answer_id = Uuid::new_v4();
        let context_id = Uuid::new_v4();
        let backlog_id = Uuid::new_v4();
        let blocker = Event {
            id: Uuid::new_v4(),
            request_id: prompt_id,
            parent_id: None,
            created_at: 3,
            project_id: None,
            task_id: None,
            outcome_id: None,
            content: EventContent::Blocker { text: "Choose a branch".into(), urgent: true },
        };
        let prompt = original_appearance(prompt_id);
        let inline_answer = Appearance {
            group_id: prompt_id,
            ..original_appearance(answer_id)
        };
        let repeated_prompt = Appearance {
            id: context_id,
            group_id: answer_id,
            repeated_context: true,
            ..prompt.clone()
        };
        let earlier_quote = Appearance {
            id: Uuid::new_v4(),
            group_id: backlog_id,
            repeated_context: true,
            ..original_appearance(answer_id)
        };
        let backlog = original_appearance(backlog_id);
        for (appearances, group_start) in [
            (vec![prompt.clone(), inline_answer, backlog.clone()], prompt_id),
            (
                vec![prompt, earlier_quote, backlog, repeated_prompt, original_appearance(answer_id)],
                context_id,
            ),
        ] {
            let mut state = BossService::disabled(Default::default()).document();
            state.chat_read_position = Some(waku_protocol::boss_chat::ChatReadPosition {
                first_unread: Some(answer_id),
            });
            state.chat_appearances = appearances;

            assert!(place_event(&mut state, &blocker, None));
            let rows = &state.chat_appearances;
            let boundary = rows.iter().position(|row| row.id == group_start).unwrap();
            assert_eq!(rows[boundary - 1].id, blocker.id);
            assert_eq!(rows[boundary - 1].priority_before, Some(group_start));
        }
    }

    #[test]
    fn boss_chat_stream_reserves_once_across_follow_up_scroll_and_reload() {
        let request = Uuid::new_v4();
        let root = std::env::temp_dir().join(format!("boss-chat-live-{request}"));
        let database = root.join("boss.sqlite");
        let service = BossService::open_database(root.clone(), database.clone()).unwrap();
        let coordinator = Uuid::new_v4();
        service.set_session_id(coordinator).unwrap();
        let submit = |id| {
            service.seed_chat_request(Prompt {
                id, text: "Investigate".into(), submitted_at: 1, project_id: None,
                reply_to: None, reply_appearance: None, reply_excerpt: None,
                routing: Routing::Pending,
            }, coordinator).unwrap();
        };
        submit(request);
        service.prepare_chat_coordinator_turn(request, coordinator, request, Intent::Request).unwrap();
        service.set_chat_viewport(None, Some(ChatViewport {
            first: request, last: request, at_tail: true, read_position: None,
        }), None).unwrap();
        let follow_up = Uuid::new_v4();
        submit(follow_up);
        let draft = Event {
            id: Uuid::new_v4(), request_id: request, parent_id: Some(request),
            created_at: 2, task_id: Some(coordinator), outcome_id: None, project_id: None,
            content: EventContent::Answer { text: "Starting".into(), intent: None },
        };
        service.reserve_chat_answers(std::slice::from_ref(&draft)).unwrap();
        let reserved = service.document();
        assert!(reserved.chat_events.is_empty());
        assert_eq!(reserved.chat_appearances[1].id, follow_up);
        assert!(reserved.chat_appearances[2].repeated_context);
        assert_eq!(reserved.chat_appearances[2].event_id, request);
        assert_eq!(reserved.chat_appearances.last().unwrap().id, draft.id);
        service.reserve_chat_answers(std::slice::from_ref(&draft)).unwrap();
        assert_eq!(service.document().revision, reserved.revision);
        let later = Uuid::new_v4();
        submit(later);
        service.set_chat_viewport(None, Some(ChatViewport {
            first: later, last: later, at_tail: false, read_position: None,
        }), None).unwrap();
        let before = service.document().chat_appearances;
        service.settle_chat_coordinator_inputs(coordinator, Uuid::new_v4(), &[request], 4,
            true, vec![(draft.id, "## Proposal\nFinish".into())]).unwrap();
        assert_eq!(service.document().chat_appearances, before);
        drop(service);
        let reopened = BossService::open_database(root.clone(), database).unwrap();
        let state = reopened.document();
        assert_eq!(state.chat_appearances, before);
        assert_eq!(state.chat_events.len(), 1);
        assert!(state.chat_events[0].content.is_proposal());
        drop(reopened);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn boss_chat_places_late_answers_ahead_without_duplicate_events() {
        let root = std::env::temp_dir().join(format!("boss-chat-placement-{}", Uuid::new_v4()));
        let service = BossService::open_database(root.clone(), root.join("boss.sqlite")).unwrap();
        let submit = |reply_to: Option<(Uuid, Uuid)>| {
            let id = Uuid::new_v4();
            service
                .register_chat_prompt(Prompt {
                    id,
                    text: "What happened?".into(),
                    submitted_at: 1,
                    project_id: None,
                    reply_to: reply_to.map(|pair| pair.0),
                    reply_appearance: reply_to.map(|pair| pair.1),
                    reply_excerpt: None,
                    routing: Routing::Pending,
                })
                .unwrap();
            id
        };
        let parent = submit(None);
        let question = submit(Some((parent, parent)));
        let first = submit(None);
        let last = submit(None);
        let next = submit(None);
        let viewport = Some(ChatViewport { first, last, at_tail: false, read_position: None });
        let event = |parent_id, content| Event {
            id: Uuid::new_v4(),
            request_id: parent,
            parent_id,
            created_at: 2,
            project_id: None,
            task_id: None,
            outcome_id: None,
            content,
        };
        let early_answer = event(Some(first), EventContent::Answer {
            intent: None,
            text: "Still in view".into(),
        });
        service.record_chat_event_at(early_answer.clone(), viewport).unwrap();

        let answer = event(
            Some(question),
            EventContent::Answer {
                intent: None,
                text: "Done".into(),
            },
        );
        let blocker = event(
            None,
            EventContent::Blocker {
                text: "Choose a branch".into(),
                urgent: true,
            },
        );
        service
            .record_chat_event_at(answer.clone(), viewport)
            .unwrap();
        service
            .record_chat_event_at(blocker.clone(), viewport)
            .unwrap();
        service
            .record_chat_event_at(answer.clone(), viewport)
            .unwrap();

        let state = service.document();
        let repeated_parent = state.chat_appearances.iter()
            .find(|row| row.event_id == parent && row.repeated_context)
            .unwrap().id;
        assert_ne!(repeated_parent, parent);
        service.set_chat_viewport(None, Some(ChatViewport {
            first: repeated_parent,
            last: answer.id,
            at_tail: false,
            read_position: None,
        }), None).unwrap();
        let reply = submit(Some((parent, repeated_parent)));
        let after_reply = service.document();
        assert_eq!(
            &after_reply.chat_appearances[..state.chat_appearances.len()],
            &state.chat_appearances,
        );
        assert_eq!(after_reply.chat_appearances.last(), Some(&original_appearance(reply)));
        let overlapping_view = Some(ChatViewport {
            first,
            last: reply,
            at_tail: false,
            read_position: None,
        });
        let later_blocker = event(None, EventContent::Blocker {
            text: "Choose a reviewer".into(),
            urgent: true,
        });
        service.record_chat_event_at(later_blocker.clone(), overlapping_view).unwrap();
        let newest_blocker = event(None, EventContent::Blocker {
            text: "Approve release notes".into(),
            urgent: true,
        });
        service.record_chat_event_at(newest_blocker.clone(), overlapping_view).unwrap();
        drop(service);
        let reopened = BossService::open_database(root.clone(), root.join("boss.sqlite")).unwrap();
        let state = reopened.document();
        let order: Vec<_> = state
            .chat_appearances
            .iter()
            .map(|row| row.event_id)
            .collect();
        assert_eq!(
            order,
            [
                parent, question, first, last, early_answer.id, parent, question,
                answer.id, blocker.id, next, reply, later_blocker.id, newest_blocker.id
            ]
        );
        assert_eq!(state.chat_events, [early_answer, answer, blocker, later_blocker, newest_blocker]);
        let saved_reply = state.chat_prompts.iter().find(|prompt| prompt.id == reply).unwrap();
        assert_eq!(saved_reply.reply_target(), Some(waku_protocol::boss_chat::ReplyTarget {
            event_id: parent,
            appearance_id: repeated_parent,
        }));
        assert_eq!(saved_reply.reply_excerpt.as_deref(), Some("What happened?"));
        drop(reopened);
        std::fs::remove_dir_all(root).unwrap();
    }
}
