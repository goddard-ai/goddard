//! Composer destinations, Boss Chat sends, and draft recovery.

use super::*;
use crate::ui::style::{DesktopStyle, TextRole};

pub(super) struct ChatRetryPayload {
    session: Uuid,
    full_access_source: Option<Uuid>,
    text: String,
    reply: Option<waku_protocol::boss_chat::ReplyTarget>,
    display: Option<String>,
    atoms: Vec<waku_protocol::model::MessageAtom>,
    attachments: Vec<crate::model::MessageAttachment>,
}

impl ChatRetryPayload {
    pub(super) fn new(session: Uuid, submission: &ComposerSubmission) -> Self {
        Self {
            session,
            full_access_source: None,
            text: submission.prompt.clone(),
            reply: submission.boss_reply,
            display: submission.display_content.clone(),
            atoms: submission.message_atoms.clone(),
            attachments: submission.attachments.clone(),
        }
    }

    fn take_retry(&self, retries: &mut Vec<(Uuid, Self)>, id: Option<Uuid>) -> Option<(Uuid, Self)> {
        let index = retries.iter().position(|(retry_id, payload)| {
            id.is_none_or(|id| id == *retry_id)
                && payload.session == self.session
                && payload.text == self.text
                && (payload.reply == self.reply
                    || (self.text == waku_protocol::boss_chat::APPROVE_PROPOSAL
                        && payload.reply.map(|target| target.event_id)
                            == self.reply.map(|target| target.event_id)))
                && payload.display == self.display
                && payload.atoms == self.atoms
                && payload.attachments == self.attachments
        })?;
        Some(retries.remove(index))
    }

    #[cfg(test)]
    pub(super) fn take_retry_id(&self, retries: &mut Vec<(Uuid, Self)>) -> Option<Uuid> {
        self.take_retry(retries, None).map(|(id, _)| id)
    }
}

/// An armed composer command: the boss chat that answers the next
/// submission and the context it attaches.
pub(in crate::app) struct BossCommand {
    /// The boss's own chat session — where the submission lands.
    pub session_id: Uuid,
    /// The boss's identity — the composer's destination chip.
    pub identity: BossIdentity,
    pub context: BossCommandContext,
}

/// What a boss-command submission attaches: the live employee whose task
/// is on screen, the deliverable a sidebar click armed, or the pending
/// memory-feedback batch.
pub(in crate::app) enum BossCommandContext {
    Employee(Uuid),
    /// Pending memory notes fold into the submission as annotations for
    /// this daemon's boss — the daemon the records belong to, needed to
    /// drain only that host's batch.
    MemoryFeedback(DaemonKey),
    Deliverable {
        path: PathBuf,
        name: String,
        directory: bool,
    },
}

/// Where the main composer lands a submission while a boss command is
/// armed: the boss chat by default, or the employee the destination chip
/// picked. A `Stale` pick names an employee that left its boss's roster —
/// sends on it refuse rather than silently rerouting to the boss the
/// draft was not written for.
pub(in crate::app) enum ComposerTarget {
    Boss,
    Employee(Uuid),
    Stale { employee: Uuid, name: String },
}

/// What a stored composer-target pick resolves to against the roster it
/// was picked from: `Unpicked` keeps the boss chat as the destination,
/// `Live` routes the send to the employee, `Stale` marks a pick whose
/// employee left the roster so callers refuse rather than reroute
/// silently.
pub(super) enum ComposerTargetPick {
    Unpicked,
    Live(Uuid),
    Stale(Uuid),
}

/// Admission intent requires both the explicit switch and the current viewed
/// employee. A pick from the Boss page or another chat cannot inherit it.
pub(in crate::app) fn employee_composer_interaction(
    context: &BossCommandContext,
    selected: Option<Uuid>,
    target: Option<Uuid>,
    switched: bool,
) -> bool {
    switched
        && matches!(context, BossCommandContext::Employee(viewed)
        if selected == Some(*viewed) && target == Some(*viewed))
}

impl BossUi {
    /// Only a restored failed draft reuses its receipt. Two fresh sends of
    /// identical text are distinct user requests, even while one is in flight.
    pub(in crate::app) fn employee_composer_submission(
        &mut self,
        employee: Uuid,
        prompt: &str,
        delivery: waku_client::AgentPromptDelivery,
    ) -> Uuid {
        self.employee_composer_submissions
            .remove(&employee)
            .filter(|stored| stored.1 == prompt && stored.2 == delivery)
            .map(|stored| stored.0)
            .unwrap_or_else(Uuid::new_v4)
    }

    pub(in crate::app) fn restore_employee_composer_submission(
        &mut self,
        employee: Uuid,
        id: Uuid,
        prompt: String,
        delivery: waku_client::AgentPromptDelivery,
    ) {
        self.employee_composer_submissions
            .insert(employee, (id, prompt, delivery));
    }

    pub(in crate::app) fn accept_employee_composer_submission(&mut self, employee: Uuid, id: Uuid) {
        if self
            .employee_composer_submissions
            .get(&employee)
            .is_some_and(|stored| stored.0 == id)
        {
            self.employee_composer_submissions.remove(&employee);
        }
    }

    /// Resolve the daemon's stored chip pick against its current roster.
    /// A session id keeps a pick stable across reorders; membership in the
    /// roster (expired employees stay listed) keeps it live, anything
    /// else — retired, unrostered, no roster received yet — reads stale.
    pub(super) fn composer_target_pick(&self, key: DaemonKey) -> ComposerTargetPick {
        let Some(employee) = self.composer_targets.get(&key).copied() else {
            return ComposerTargetPick::Unpicked;
        };
        match self.recent.get(&key) {
            Some(roster) if roster.contains(&employee) => ComposerTargetPick::Live(employee),
            _ => ComposerTargetPick::Stale(employee),
        }
    }
}

/// The roster pick an armed command honors. An employee chat's composer
/// names only two destinations — the boss and the employee the chat
/// belongs to — so a pick made for a colleague elsewhere resolves
/// unpicked here rather than retargeting the draft onto them. The chat's
/// own employee keeps its pick, live or stale; every other armed context
/// keeps the whole roster's.
pub(super) fn composer_target_pick_for_context(
    context: &BossCommandContext,
    pick: ComposerTargetPick,
) -> ComposerTargetPick {
    let picked = match pick {
        ComposerTargetPick::Live(employee) | ComposerTargetPick::Stale(employee) => employee,
        ComposerTargetPick::Unpicked => return pick,
    };
    match context {
        BossCommandContext::Employee(chat) if picked != *chat => ComposerTargetPick::Unpicked,
        _ => pick,
    }
}

/// Keep the accepted draft and its armed context together while asking the
/// owning daemon for the current chat. Pushes are only a cache hint here.
pub(super) struct BossComposerSend {
    pub(super) command: BossCommand,
    pub(super) submission: ComposerSubmission,
}

impl BossCommand {
    pub(super) fn resolve(
        &mut self,
        operation: BossOperation,
        mut request: impl FnMut(waku_client::Command) -> anyhow::Result<waku_client::ResponsePayload>,
    ) -> anyhow::Result<(AgentSession, Project)> {
        let waku_client::ResponsePayload::Boss {
            result: BossResult::Session { session, project },
        } = request(waku_client::Command::Boss { operation })?
        else {
            anyhow::bail!("invalid Boss chat response");
        };
        anyhow::ensure!(project.id == self.identity.id, "Boss identity changed");
        // Open returns a list projection. Hydrate before preparing a runtime
        // so the new chat keeps its permissions, model options and handoff.
        let waku_client::ResponsePayload::Session {
            session: Some(hydrated),
        } = request(waku_client::Command::HydrateSession {
            session_id: session.id,
        })?
        else {
            anyhow::bail!("the active Boss chat is unavailable");
        };
        anyhow::ensure!(
            hydrated.id == session.id
                && hydrated.project_id == project.id
                && hydrated.boss_managed
                && hydrated.planning.is_none()
                && hydrated.archived_at.is_none(),
            "the active Boss chat changed while opening"
        );
        self.session_id = hydrated.id;
        Ok((hydrated, *project))
    }
}

impl Waku {
    /// The boss chat a main-composer submission answers to while armed —
    /// a live employee's task is on screen or a sidebar deliverable was
    /// clicked — plus the context it attaches. `None` leaves the
    /// submission aimed at the selected session.
    pub(in crate::app) fn composer_boss_command(&self) -> Option<BossCommand> {
        // Big Picture retargets the composer at its own card; its
        // submission paths don't consult this either way.
        if self.big_picture.is_open() {
            return None;
        }
        // Pending memory notes reroute the next submission at their boss —
        // live while the Memory page (or the boss chat itself) is on screen.
        if let Some(key) = self.memory_feedback_armed_daemon()
            && let Some(state) = self.boss_ui.states.get(&key)
            && let Some(session_id) = state.session_id
        {
            return Some(BossCommand {
                session_id: session_id,
                identity: state.identity.clone(),
                context: BossCommandContext::MemoryFeedback(key),
            });
        }
        if let Some((key, deliverable_id)) = self.boss_ui.command_deliverable {
            let command = self.boss_ui.states.get(&key).and_then(|state| {
                state
                    .deliverables
                    .iter()
                    .find(|deliverable| deliverable.id == deliverable_id)
                    .and_then(|deliverable| {
                        Some(BossCommand {
                            session_id: state.session_id?,
                            identity: state.identity.clone(),
                            context: BossCommandContext::Deliverable {
                                path: PathBuf::from(&deliverable.path),
                                name: deliverable.name.clone(),
                                directory: deliverable.directory,
                            },
                        })
                    })
            });
            // A dismissed or aged-out deliverable disarms silently, falling
            // through to the viewed-employee check.
            if let Some(command) = command {
                return Some(command);
            }
        }
        let employee_id = self.state.selected_session?;
        if !self.boss_ui.identities.contains_key(&employee_id) {
            return None;
        }
        self.employee_boss_command(employee_id)
    }

    fn employee_boss_command(&self, employee_id: Uuid) -> Option<BossCommand> {
        let key = self.daemons.session_owner(employee_id);
        let state = self.boss_ui.states.get(&key)?;
        Some(BossCommand {
            session_id: state.session_id?,
            identity: state.identity.clone(),
            context: BossCommandContext::Employee(employee_id),
        })
    }

    /// The daemon whose boss owns an armed command — the chat submissions
    /// land on and the roster the target chip lists.
    pub(in crate::app) fn composer_command_daemon(
        &self,
        command: &BossCommand,
    ) -> Option<DaemonKey> {
        self.boss_ui
            .states
            .iter()
            .find_map(|(key, state)| (state.identity.id == command.identity.id).then_some(*key))
    }

    /// The chip pick for an armed command's daemon: `Boss` until the user
    /// picks an employee off the menu. A pick names a session id, not a
    /// row, so roster reorders cannot retarget it; one whose employee
    /// left the roster comes back `Stale` so sends refuse closed instead
    /// of landing on the boss chat.
    pub(in crate::app) fn composer_target(&self, command: &BossCommand) -> ComposerTarget {
        let Some(key) = self.composer_command_daemon(command) else {
            return ComposerTarget::Boss;
        };
        match composer_target_pick_for_context(
            &command.context,
            self.boss_ui.composer_target_pick(key),
        ) {
            ComposerTargetPick::Unpicked => ComposerTarget::Boss,
            ComposerTargetPick::Live(employee) => ComposerTarget::Employee(employee),
            ComposerTargetPick::Stale(employee)
                if self.boss_ui.states.get(&key).is_some_and(|state| {
                    state.employee_prompt_controls.contains_key(&employee)
                }) =>
            {
                ComposerTarget::Employee(employee)
            }
            ComposerTargetPick::Stale(employee) => ComposerTarget::Stale {
                employee,
                name: self.employee_target_name(employee),
            },
        }
    }

    /// The label a picked employee wears on the chip and in refusal
    /// toasts — its persona name, falling back to the session title and
    /// then a bare "Employee" once even the roster record is gone.
    fn employee_target_name(&self, employee: Uuid) -> String {
        self.boss_ui
            .identities
            .get(&employee)
            .map(|identity| identity.name.clone())
            .or_else(|| {
                self.state
                    .sessions
                    .iter()
                    .find(|session| session.id == employee)
                    .map(|session| session.title.clone())
            })
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| tr!("boss.trigger_employee"))
    }

    /// The identity a picked employee wears on the chip and in the send-to
    /// menu — its persona identity while the roster knows it, a
    /// name-derived stand-in once it does not, so the row never loses its
    /// face.
    fn employee_target_identity(&self, employee: Uuid) -> BossIdentity {
        self.boss_ui
            .identities
            .get(&employee)
            .cloned()
            .unwrap_or_else(|| {
                let name = self.employee_target_name(employee);
                BossIdentity {
                    id: employee,
                    name: name.clone(),
                    avatar_seed: name,
                    avatar_style: AvatarStyle::default(),
                }
            })
    }

    /// Record the destination chip's pick for one boss daemon — `None`
    /// restores the boss chat as the landing.
    pub(in crate::app) fn set_composer_target_for(
        &mut self,
        key: DaemonKey,
        target: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
        if self.boss_ui.composer_targets.get(&key).copied() == target {
            return;
        }
        let interaction = self.composer_boss_command().and_then(|command| {
            let was_boss = matches!(self.composer_target(&command), ComposerTarget::Boss);
            employee_composer_interaction(
                &command.context,
                self.state.selected_session,
                target,
                was_boss,
            )
            .then_some(target)
            .flatten()
        });
        self.boss_ui.employee_composer_interactions.remove(&key);
        if let Some(employee) = interaction {
            self.boss_ui
                .employee_composer_interactions
                .insert(key, employee);
        }
        match target {
            Some(employee) => {
                self.boss_ui.composer_targets.insert(key, employee);
            }
            None => {
                self.boss_ui.composer_targets.remove(&key);
            }
        }
        self.sync_composer_placeholder(cx);
        cx.notify();
    }

    /// The attachment a boss-command submission carries: a session
    /// reference for the viewed employee, the published file itself for
    /// an armed deliverable. Its mention token splices into the provider-
    /// facing prompt while the chip lands in the boss transcript's bubble.
    /// Memory feedback carries none — its notes ride the submission's
    /// annotations instead.
    fn boss_command_attachment(&self, context: &BossCommandContext) -> Option<MessageAttachment> {
        Some(match context {
            BossCommandContext::Employee(session_id) => {
                let name = self
                    .boss_ui
                    .identities
                    .get(session_id)
                    .map(|identity| identity.name.clone())
                    .unwrap_or_default();
                MessageAttachment {
                    path: PathBuf::new(),
                    mention: composer::session_token(*session_id, &name),
                    name,
                    is_dir: false,
                    is_image: false,
                    blob_reference: None,
                    pasted_text_preview: None,
                    session_id: Some(*session_id),
                }
            }
            BossCommandContext::Deliverable {
                path,
                name,
                directory,
            } => MessageAttachment {
                mention: if *directory {
                    format!("{}/", path.display())
                } else {
                    path.display().to_string()
                },
                path: path.clone(),
                name: name.clone(),
                is_dir: *directory,
                is_image: image_preview::image_format_for_name(name).is_some(),
                blob_reference: None,
                pasted_text_preview: None,
                session_id: None,
            },
            // Drained ahead of the attachment read — unreachable here.
            BossCommandContext::MemoryFeedback(_) => return None,
        })
    }

    /// Request panels show a task transcript, but their coordinator can
    /// retire between sends. Boss Chat owns reopening and durable delivery.
    pub(in crate::app) fn boss_submission_key_for(&self, session: &AgentSession) -> Option<DaemonKey> {
        if self.boss_ui.request_sessions.contains(&session.id) {
            return Some(self.daemons.session_owner(session.id));
        }
        self.boss_chat_key_for(session)
    }

    /// Resolve an armed send on its owning daemon before any runtime-scoped
    /// send or queue decision. Neither Boss nor catalog pushes need to arrive.
    pub(in crate::app) fn submit_routed_boss_chat(
        &mut self,
        key: DaemonKey,
        session: Uuid,
        mut submission: ComposerSubmission,
        cx: &mut Context<Self>,
    ) {
        use waku_protocol::boss_chat::{APPROVE_PROPOSAL, Prompt, Routing};
        let panel_request = if self.boss_ui.request_sessions.contains(&session) {
            let Some(request) = self.boss_ui.states.get(&key).and_then(|state| {
                state.chat_requests.iter().find(|row| row.coordinator_session == Some(session))
            }) else {
                self.restore_composer_submission(session, submission, cx);
                self.show_toast(tr!("boss.unreachable"));
                return;
            };
            Some(request.id)
        } else {
            None
        };
        let approval_event = submission.boss_reply
            .filter(|_| submission.prompt == APPROVE_PROPOSAL)
            .map(|target| target.event_id);
        let approval = approval_event.is_some();
        let Some(client) = self.daemons.supervisor(key).map(|daemon| daemon.client()) else {
            if !approval {
                self.restore_composer_submission(session, submission, cx);
            }
            self.show_toast(tr!("boss.unreachable"));
            return;
        };
        if let Some(event_id) = approval_event
            && !self.boss_ui.proposal_approvals_in_flight.insert((key, event_id))
        {
            return;
        }
        let mut retry_payload = ChatRetryPayload::new(session, &submission);
        let retry = self.boss_ui.chat_retry.get_mut(&key)
            .and_then(|retries| retry_payload.take_retry(retries, submission.queued_id));
        let id = if let Some((id, original)) = retry {
            retry_payload = original;
            submission.boss_reply = retry_payload.reply;
            id
        } else {
            let (source, full_access) = submission.boss_chat_access
                .unwrap_or_else(|| (session, self.boss_chat_has_full_access(session)));
            // A coordinator's runtime mode cannot grant Boss Chat access.
            retry_payload.full_access_source = (panel_request.is_none() && full_access).then_some(source);
            submission.queued_id.unwrap_or_else(Uuid::new_v4)
        };
        submission.queued_id = Some(id);
        if let Some(preview) = submission.transcript_preview() {
            if panel_request.is_some() {
                self.show_employee_prompt_preview(session, preview, cx);
                if self.transcript_session_id() == Some(session) && submission.boss_reply.is_none() {
                    self.scroll_transcript_to_bottom(cx);
                }
            } else {
                let previews = self.boss_ui.chat_previews.entry(key).or_default();
                if !previews.iter().any(|message| message.id == id) {
                    previews.push(preview);
                    self.refresh_runtime_submission_indicator(session, cx);
                }
            }
        }
        let prompt = Prompt {
            id,
            text: submission.prompt.clone(),
            submitted_at: 0,
            project_id: None,
            reply_to: submission.boss_reply.map(|target| target.event_id).or(panel_request),
            reply_appearance: submission.boss_reply.map(|target| target.appearance_id),
            reply_excerpt: None,
            full_access_source: retry_payload.full_access_source,
            routing: Routing::Pending,
        };
        let operation = BossOperation::SubmitChatPrompt {
            prompt,
            presentation: Some(waku_protocol::PromptPresentation {
                boss_reply: submission.boss_reply,
                content: None,
                display_content: submission.display_content.clone(),
                atoms: submission.message_atoms.clone(),
                from_durable_queue: false,
            }),
            attachments: submission.attachments.clone(),
        };
        if approval {
            cx.notify();
        }
        cx.spawn(async move |this, cx| {
            let (result, approval_state) = cx
                .background_executor()
                .spawn(async move {
                    let result = client.request(
                        Uuid::nil(),
                        Uuid::nil(),
                        waku_client::Command::Boss { operation },
                    );
                    // Keep the progress state through the first authoritative
                    // read so a routing ack cannot briefly restore the button.
                    let approval_state = if approval && matches!(
                        &result,
                        Ok(waku_client::ResponsePayload::Boss {
                            result: BossResult::ChatRouting {
                                routing: Routing::Classified { .. } | Routing::Routed { .. },
                            },
                        })
                    ) {
                        client.boss_chat_state(false).ok()
                    } else {
                        None
                    };
                    (result, approval_state)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(state) = approval_state {
                    let _ = this.boss_tx.send((key, state));
                    this.apply_boss_events(false, cx);
                }
                if let Some(event_id) = approval_event {
                    this.boss_ui.proposal_approvals_in_flight.remove(&(key, event_id));
                }
                let recorded = matches!(
                    &result,
                    Ok(waku_client::ResponsePayload::Boss {
                        result: BossResult::ChatRouting { .. }
                    })
                );
                let failure = match result {
                    Ok(waku_client::ResponsePayload::Boss {
                        result: BossResult::ChatRouting { routing },
                    }) => match routing {
                        Routing::Retry { message } => Some((message, true)),
                        Routing::Clarify { message } => Some((message, false)),
                        Routing::Pending if approval => Some((tr!("boss.proposal_approval_unconfirmed").to_string(), true)),
                        _ => None,
                    },
                    Ok(_) => Some((tr!("boss.unreachable").to_string(), true)),
                    Err(error) => Some((error.to_string(), true)),
                };
                if recorded {
                    this.record_sent_annotations(session, id, &submission.annotations);
                }
                if panel_request.is_some() {
                    this.take_employee_prompt_preview(session, id);
                } else if let Some(previews) = this.boss_ui.chat_previews.get_mut(&key) {
                    if !recorded {
                        previews.retain(|message| message.id != id);
                        if previews.is_empty() {
                            this.boss_ui.chat_previews.remove(&key);
                        }
                    } else if let Some(preview) = previews.iter().find(|message| message.id == id)
                        && let Some(chat) = this.state.session_mut(session)
                        && !chat.messages.iter().any(|message| message.id == id)
                    {
                        chat.messages.push(preview.clone());
                    }
                }
                this.refresh_runtime_submission_indicator(session, cx);
                if let Some((message, retry)) = failure {
                    if retry
                        && this
                            .boss_ui
                            .states
                            .get(&key)
                            .is_some_and(|state| panel_request.is_some() || state.session_id == Some(session))
                    {
                        let retries = this.boss_ui.chat_retry.entry(key).or_default();
                        retries.retain(|(retry_id, _)| *retry_id != id);
                        retries.push((id, retry_payload));
                        if !approval
                            && let Some(chat) = this.state.sessions.iter().find(|chat| chat.id == session)
                        {
                            this.recover_runtime_submissions(
                                session,
                                chat.project_id,
                                VecDeque::from([submission]),
                                cx,
                            );
                        }
                    }
                    this.show_toast(message);
                }
                this.refresh_boss_states(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::app) fn retry_boss_chat_prompt(
        &mut self,
        key: DaemonKey,
        mut prompt: waku_protocol::boss_chat::Prompt,
        message: Message,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = self.daemons.supervisor(key).map(|daemon| daemon.client()) else {
            self.show_toast(tr!("boss.unreachable"));
            return;
        };
        let id = prompt.id;
        if !self.boss_ui.chat_retries_in_flight.insert(id) {
            return;
        }
        prompt.routing = waku_protocol::boss_chat::Routing::Pending;
        let operation = BossOperation::SubmitChatPrompt {
            prompt,
            presentation: Some(waku_protocol::PromptPresentation {
                boss_reply: None,
                content: None,
                display_content: message.display_content,
                atoms: message.atoms,
                from_durable_queue: false,
            }),
            attachments: message.attachments,
        };
        cx.spawn(async move |this, cx| {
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
            let _ = this.update(cx, |this, cx| {
                this.boss_ui.chat_retries_in_flight.remove(&id);
                if let Err(error) = result {
                    this.show_toast(error.to_string());
                }
                this.refresh_boss_states(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn boss_chat_has_full_access(&self, session: Uuid) -> bool {
        self.state.sessions.iter().any(|chat| {
            chat.id == session && chat.runtime_mode == crate::model::RuntimeMode::FullAccess
        })
    }

    pub(in crate::app) fn submit_boss_composer_command(
        &mut self,
        command: BossCommand,
        mut submission: ComposerSubmission,
        steer: bool,
        cx: &mut Context<Self>,
    ) {
        let restore_session = match command.context {
            BossCommandContext::Employee(id) => id,
            _ => self.state.selected_session.unwrap_or(command.session_id),
        };
        let navigate = self.state.selected_session == Some(restore_session)
            || !matches!(command.context, BossCommandContext::Employee(_));
        let Some(key) = self.composer_command_daemon(&command) else {
            self.restore_composer_submission(restore_session, submission, cx);
            return;
        };
        let Some(client) = self.daemons.supervisor(key).map(|daemon| daemon.client()) else {
            self.restore_composer_submission(restore_session, submission, cx);
            self.show_toast(tr!("boss.unreachable"));
            return;
        };
        let operation = boss_open_operation();
        let queue_background = self.live_deliverable_page().is_some();
        let old = command.session_id;
        submission.boss_chat_access = Some((old, self.boss_chat_has_full_access(old)));
        let mut command = command;
        cx.spawn(async move |this, cx| {
            let (command, result) = cx
                .background_executor()
                .spawn(async move {
                    let result = command.resolve(operation, |command| {
                        client.request(Uuid::nil(), Uuid::nil(), command)
                    });
                    (command, result)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let send = BossComposerSend {
                    command,
                    submission,
                };
                let (session, project) = match result {
                    Ok(opened) => opened,
                    Err(error) => {
                        // No context was drained or disarmed yet: restore the
                        // original draft on its employee/deliverable surface.
                        this.restore_composer_submission(restore_session, send.submission, cx);
                        this.show_toast(tr!("boss.failed", error = error));
                        cx.notify();
                        return;
                    }
                };
                let id = session.id;
                this.daemons.claim_project(project.id, key);
                this.boss_ui.projects.insert(project.id, project);
                this.daemons.claim_session(id, key);
                if let Some(existing) = this.state.sessions.iter_mut().find(|entry| entry.id == id)
                {
                    // Keep newer live events if an attach beat this snapshot.
                    if !existing.detail_loaded {
                        *existing = session;
                    }
                } else {
                    this.state.sessions.push(session);
                }
                if let Some(state) = this.boss_ui.states.get_mut(&key)
                    && state.session_id == Some(old)
                {
                    state.session_id = Some(id);
                }
                let (id, submission) =
                    this.boss_command_submission_parts(send.command, send.submission, navigate, cx);
                if steer && !queue_background {
                    this.steer_session_submission(id, submission, cx);
                } else {
                    this.submit_composer_submission_to_with_canned(
                        id,
                        submission,
                        None,
                        queue_background,
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    /// The armed boss command's shared landing: the context attachment
    /// folds into the submission, the armed deliverable clears, and the boss
    /// chat comes on screen so the command's destination is visible.
    /// Returns the boss chat session the caller submits or steers to.
    fn boss_command_submission_parts(
        &mut self,
        command: BossCommand,
        mut submission: ComposerSubmission,
        navigate: bool,
        cx: &mut Context<Self>,
    ) -> (Uuid, ComposerSubmission) {
        if let BossCommandContext::MemoryFeedback(daemon) = command.context {
            // Pending notes fold into the submission as numbered
            // annotations — merged with whatever the draft already staged
            // and kept in global creation order, so "Annotation N" in the
            // prompt, the bubble, and any reply citations all agree. A
            // failed send restores the drained batch through the ordinary
            // submission-restore path.
            let drained = self.drain_memory_feedback(daemon, cx);
            if !drained.is_empty() {
                let body = submission
                    .prompt
                    .strip_prefix(&annotation_prompt_prefix(&submission.annotations))
                    .unwrap_or(submission.prompt.as_str())
                    .trim_end()
                    .to_owned();
                submission.annotations.extend(drained);
                submission
                    .annotations
                    .sort_by_key(|annotation| annotation.id);
                // Feedback reads as a request — the Boss decides how to
                // reconcile its memory; nothing claims a record changed.
                let instruction = "Please consider this memory feedback and update the Boss-managed memory if appropriate.";
                submission.prompt = format!(
                    "{}{instruction}\n\n{body}",
                    annotation_prompt_prefix(&submission.annotations)
                )
                .trim_end()
                .to_owned();
                submission.display_content =
                    Some(annotation_bubble_content(&submission.annotations, &body));
                submission.human_content = if body.is_empty() {
                    Some(annotation_display_content(&submission.annotations))
                } else {
                    None
                };
                self.show_toast(tr!("memory.feedback_sent"));
                self.note_user_message_target(command.session_id);
                // Re-activating the already-viewed boss chat resets its
                // transcript before the send path can honor the reader's
                // scroll preference.
                if self.state.selected_session != Some(command.session_id) {
                    self.request_session_activation(
                        command.session_id,
                        SessionActivationTransition::Visit,
                        cx,
                    );
                }
                self.sync_composer_placeholder(cx);
            }
            return (command.session_id, submission);
        }
        let Some(attachment) = self.boss_command_attachment(&command.context) else {
            return (command.session_id, submission);
        };
        // The same token `merged_submission` appends: a session
        // reference's `[session ...]` form, a file's `@mention`.
        let token = composer::session_attachment_token(&attachment)
            .unwrap_or_else(|| format!("@{}", attachment.mention));
        // The bubble keeps the typed text — the context rides as its
        // attachment chip, not as mention syntax.
        if submission.display_content.is_none() {
            submission.display_content = Some(submission.prompt.trim_end().to_owned());
        }
        let prompt = submission.prompt.trim_end().to_owned();
        submission.prompt = if prompt.is_empty() {
            token
        } else {
            format!("{prompt} {token}")
        };
        submission.attachments.push(attachment);
        if navigate {
            self.boss_ui.command_deliverable = None;
            self.unmount_deliverable_page(cx);
            // Preserve the existing scroll position when the Boss chat is already open.
            if self.state.selected_session != Some(command.session_id) {
                self.request_session_activation(
                    command.session_id,
                    SessionActivationTransition::Visit,
                    cx,
                );
            }
        }
        self.note_user_message_target(command.session_id);
        // Activation only syncs the hint when the session actually changed;
        // commanding the already-viewed boss chat leaves it to re-read.
        self.sync_composer_placeholder(cx);
        (command.session_id, submission)
    }

    /// Keep the composer hint honest about where Enter sends: an armed
    /// boss command goes to the boss chat — the employee on screen or the
    /// armed deliverable riding along as its attachment — everything else to
    /// the selected task.
    pub(in crate::app) fn direct_employee_prompt_control(
        &self,
    ) -> Option<waku_client::boss::EmployeePromptControl> {
        self.employee_prompt_control(&self.composer_boss_command()?)
    }

    pub(in crate::app) fn employee_prompt_control(
        &self,
        command: &BossCommand,
    ) -> Option<waku_client::boss::EmployeePromptControl> {
        let target = self.composer_target(command);
        let employee = match target {
            ComposerTarget::Employee(employee) | ComposerTarget::Stale { employee, .. } => employee,
            ComposerTarget::Boss => return None,
        };
        let key = self.composer_command_daemon(command)?;
        let state = self.boss_ui.states.get(&key)?;
        let mut control = state
            .employee_prompt_controls
            .get(&employee)
            .cloned()
            .unwrap_or_else(|| state.employee_prompt_control(employee));
        if let Some(adopter) = self
            .state
            .sessions
            .iter()
            .find(|session| session.id == employee)
            .and_then(|session| match &session.workspace {
                SessionWorkspace::Worktree { adopted_by, .. } => *adopted_by,
                _ => None,
            })
        {
            control.reason.get_or_insert_with(|| {
                "This employee's workspace has been taken over by another employee.".into()
            });
            control.successor_id.get_or_insert(adopter);
        }
        Some(control)
    }

    pub(in crate::app) fn sync_composer_placeholder(&self, cx: &mut Context<Self>) {
        let blocked = self
            .direct_employee_prompt_control()
            .is_some_and(|control| control.reason.is_some());
        self.composer
            .update(cx, |composer, cx| composer.set_read_only(blocked, cx));
        // Big Picture writes its own hint while it holds the composer.
        if self.big_picture.is_open() {
            return;
        }
        let placeholder = self.composer_boss_command().as_ref().map_or_else(
            || tr!("input.do_anything"),
            |command| self.boss_command_placeholder(command),
        );
        self.composer
            .update(cx, |composer, cx| composer.set_placeholder(placeholder, cx));
    }

    pub(in crate::app) fn boss_command_placeholder(&self, command: &BossCommand) -> String {
        match self.composer_target(command) {
            ComposerTarget::Employee(employee) => tr!(
                "boss.command_placeholder_direct",
                name = self.employee_target_name(employee)
            ),
            // The chip keeps naming the picked employee — the send
            // itself refuses, so the hint stays honest about intent.
            ComposerTarget::Stale { name, .. } => {
                tr!("boss.command_placeholder_direct", name = name)
            }
            ComposerTarget::Boss => match command.context {
                BossCommandContext::Employee(..) => {
                    tr!("boss.command_placeholder_employee")
                }
                BossCommandContext::Deliverable { .. } => {
                    tr!("boss.command_placeholder_deliverable")
                }
                BossCommandContext::MemoryFeedback(_) => {
                    tr!("boss.command_placeholder_memory_feedback")
                }
            },
        }
    }

    /// The composer's destination chip while a boss command is armed: the
    /// face and name Enter's draft lands on — the boss by default, or the
    /// employee picked off this menu, which sends over the roster's
    /// control channel instead of commanding the boss. A stale pick keeps
    /// its employee's name so the chip never claims a destination a send
    /// would silently miss.
    pub(in crate::app) fn render_boss_command_chip(
        &self,
        command: &BossCommand,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // The workspace footer already names the boss when the command's
        // own chat is the viewed session — one avatar and name, not two.
        if self.workspace_subject().0 == Some(command.session_id) {
            return None;
        }
        let theme = Theme::current(cx);
        let key = self.composer_command_daemon(command)?;
        let target = self.composer_target(command);
        let (chip_name, chip_identity) = match &target {
            ComposerTarget::Boss => (
                command.identity.name.clone(),
                Some(command.identity.clone()),
            ),
            ComposerTarget::Employee(employee) | ComposerTarget::Stale { employee, .. } => {
                let name = self.employee_target_name(*employee);
                (name, Some(self.employee_target_identity(*employee)))
            }
        };
        // Menu rows are a prebuilt snapshot: the items closure and its row
        // renders run inside the card's own paint, where the entity is
        // already borrowed, so faces come from the avatar cache only.
        let picked = self.boss_ui.composer_targets.get(&key).copied();
        // An employee chat's send-to menu holds only its own employee
        // beside the boss — colleagues stay off the chat's composer
        // entirely. The row does not need roster membership: a retired
        // employee's page still offers it, and the pick reads stale on
        // send. Other armed contexts keep the whole roster.
        let chat_employee = match &command.context {
            BossCommandContext::Employee(employee) => Some(*employee),
            _ => None,
        };
        // The check lands on the destination a send would take: the
        // chat's own employee when picked, the boss for anything else an
        // employee page cannot honor.
        let boss_selected = match chat_employee {
            Some(employee) => picked != Some(employee),
            None => picked.is_none(),
        };
        let boss_face = self.boss_avatar_cached(&command.identity, 18.0);
        let boss_identity = command.identity.clone();
        let boss_detail = chat_employee.map(|_| tr!("boss.command_target_boss"));
        let employees: Vec<(Uuid, BossIdentity, Option<String>)> = match chat_employee {
            Some(employee) => vec![(
                employee,
                self.employee_target_identity(employee),
                Some(tr!("boss.command_target_employee")),
            )],
            None => self
                .boss_ui
                .recent
                .get(&key)
                .into_iter()
                .flatten()
                .filter_map(|employee| {
                    let identity = self.boss_ui.identities.get(employee)?.clone();
                    let job_title = self
                        .boss_ui
                        .job_titles
                        .get(employee)
                        .cloned()
                        .unwrap_or_default();
                    let detail = match (
                        job_title.is_empty(),
                        self.boss_ui.expired.contains(employee),
                    ) {
                        (false, true) => {
                            format!("{} · {}", job_title, tr!("boss.employee_finished"))
                        }
                        (true, true) => tr!("boss.employee_finished"),
                        _ => job_title,
                    };
                    Some((*employee, identity, (!detail.is_empty()).then_some(detail)))
                })
                .collect(),
        };
        let employee_faces: Vec<Option<Arc<gpui::RenderImage>>> = employees
            .iter()
            .map(|(_, identity, _)| self.boss_avatar_cached(identity, 18.0))
            .collect();
        let weak = cx.entity().downgrade();
        let handle = self.menu_handle("boss-composer-target", cx);
        let trigger = div()
            .id("boss-command-chip")
            .flex_none()
            .h(px(26.0))
            .pl(px(5.0))
            .pr(px(7.0))
            .rounded(px(8.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .ui_text(TextRole::Action)
            .cursor_default()
            .focus_visible(|style| style.bg(theme.focus_highlight()))
            .when(handle.is_open(), |element| element.bg(theme.overlay))
            .hover(|element| element.bg(theme.overlay))
            .tooltip(Tooltip::text(tr!(
                "boss.command_hint",
                name = chip_name.clone()
            )))
            .when_some(chip_identity, |element, identity| {
                element.child(self.boss_avatar(&identity, 16.0, cx))
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.text_secondary)
                    .child(SharedString::from(chip_name)),
            )
            .child(icon(
                "icons/chevron-down.svg",
                10.5,
                theme.affordance_icon(),
            ));
        Some(dropdown_menu(
            trigger,
            SharedString::from("boss-composer-target-menu"),
            &handle,
            MenuAlign::AboveLeft,
            move |cx| {
                let mut items = Vec::new();
                items.push(MenuItem::Header(tr!("boss.command_send_to").into()));
                {
                    let weak = weak.clone();
                    items.push(
                        MenuItem::custom({
                            let theme = Theme::current(cx);
                            let boss_face = boss_face.clone();
                            let identity = boss_identity.clone();
                            let name = boss_identity.name.clone();
                            let detail = boss_detail.clone();
                            move |_, _| {
                                target_row(
                                    boss_face.clone(),
                                    &identity,
                                    &name,
                                    detail.clone(),
                                    boss_selected,
                                    &theme,
                                )
                            }
                        })
                        .on_click(move |_, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.set_composer_target_for(key, None, cx);
                            });
                        }),
                    );
                }
                if employees.is_empty() {
                    items.push(
                        MenuItem::new(tr!("boss.command_no_employees"), move |_, _| {})
                            .disabled(true),
                    );
                } else {
                    items.push(MenuItem::Separator);
                    for (index, (employee, identity, detail)) in employees.iter().enumerate() {
                        let weak = weak.clone();
                        let employee = *employee;
                        items.push(
                            MenuItem::custom({
                                let theme = Theme::current(cx);
                                let face = employee_faces[index].clone();
                                let identity = identity.clone();
                                let name = identity.name.clone();
                                let detail = detail.clone();
                                let selected = picked == Some(employee);
                                move |_, _| {
                                    target_row(
                                        face.clone(),
                                        &identity,
                                        &name,
                                        detail.clone(),
                                        selected,
                                        &theme,
                                    )
                                }
                            })
                            .on_click(move |_, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.set_composer_target_for(key, Some(employee), cx);
                                });
                            }),
                        );
                    }
                }
                items
            },
        ))
    }
}

/// One row of the composer's target menu: the cached face or lettered
/// placeholder, the recipient's name over an optional detail line (job
/// title, "Finished"), and a trailing check on the live pick. Drawn from
/// captured state — menu rows render inside the card's own paint, where
/// the entity is already borrowed.
fn target_row(
    face: Option<Arc<gpui::RenderImage>>,
    identity: &BossIdentity,
    name: &str,
    detail: Option<String>,
    selected: bool,
    theme: &Theme,
) -> AnyElement {
    let circular = boss_moods::circular_frame(identity.avatar_style);
    let avatar: AnyElement = if let Some(image) = face {
        let image = gpui::img(image).size(px(18.0));
        if circular {
            image.rounded_full().into_any_element()
        } else {
            image.rounded(px(6.0)).into_any_element()
        }
    } else {
        let placeholder = div().size(px(18.0));
        let placeholder = if circular {
            placeholder.rounded_full()
        } else {
            placeholder.rounded(px(6.0))
        };
        placeholder
            .bg(theme.overlay)
            .flex()
            .items_center()
            .justify_center()
            .text_size(sp(10.0))
            .text_color(theme.text_tertiary)
            .child(name.chars().next().unwrap_or('B').to_string())
            .into_any_element()
    };
    div()
        .w(px(260.0))
        .py(px(4.0))
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(avatar)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .ui_text(TextRole::RowTitle)
                        .font_weight(if selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(theme.text)
                        .child(name.to_owned()),
                )
                .when_some(detail, |element, detail| {
                    element.child(
                        div()
                            .w_full()
                            .mt(px(2.0))
                            .truncate()
                            .text_size(sp(11.5))
                            .line_height(sp(13.0))
                            .text_color(theme.text_tertiary)
                            .child(detail),
                    )
                }),
        )
        .when(selected, |element| {
            element.child(icon("icons/check.svg", 11.0, theme.text_tertiary))
        })
        .into_any_element()
}
