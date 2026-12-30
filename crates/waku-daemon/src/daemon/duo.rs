use super::*;
use waku_protocol::boss::{BossOperation, BossResult};
use waku_protocol::duo::DuoOperation;
use waku_protocol::model::RuntimeMode;

impl WakuBackend {
    pub(super) fn duo_session_id(&self) -> Uuid {
        waku_protocol::duo::session_id(self.boss.identity_and_session().0.id)
    }

    pub(super) fn handle_duo_operation(
        &self,
        caller: Option<Uuid>,
        action: DuoOperation,
        events: &EventSink,
    ) -> anyhow::Result<BossResult> {
        let session_id = self.duo_session_id();
        let project_id_reserved =
            waku_protocol::duo::project_id(self.boss.identity_and_session().0.id);
        match action {
            DuoOperation::Open {
                provider,
                model,
                mode,
            } => {
                anyhow::ensure!(caller.is_none(), "only the human can open Duo");
                self.open_duo(provider, model, mode)
            }
            DuoOperation::Delegate { prompt, project_id } => {
                anyhow::ensure!(
                    caller == Some(session_id),
                    "only Duo can delegate a Duo request"
                );
                anyhow::ensure!(
                    !prompt.trim().is_empty(),
                    "Duo delegation requires a prompt"
                );
                let project = {
                    let state = self.task_state.lock();
                    project_id
                        .map(|id| {
                            state
                                .projects
                                .iter()
                                .find(|project| {
                                    project.id == id
                                        && id != project_id_reserved
                                        && id != self.boss.identity_and_session().0.id
                                })
                                .map(|project| {
                                    format!("{} ({})", project.name, project.path.display())
                                })
                                .ok_or_else(|| anyhow!("unknown project {id}"))
                        })
                        .transpose()?
                };
                let (provider, model, mode) = {
                    let state = self.task_state.lock();
                    let session = state
                        .sessions
                        .iter()
                        .find(|session| session.id == session_id)
                        .ok_or_else(|| anyhow!("Duo conversation is missing"))?;
                    (
                        session.provider,
                        session.model.clone(),
                        session.runtime_mode,
                    )
                };
                let BossResult::Session { session, .. } = self.handle_boss_operation(
                    None,
                    BossOperation::Open {
                        provider,
                        model,
                        mode,
                    },
                    events,
                )?
                else {
                    bail!("could not open Boss for Duo delegation")
                };
                let request_id = Uuid::new_v4();
                let project = project
                    .map(|project| format!("\nProject context for this request: {project}"))
                    .unwrap_or_default();
                let envelope = format!(
                    "Request from Duo ({session_id}), request {request_id}.{project}\n\n{prompt}\n\n\
                    Supervise this work through your existing employees. Return relevant results to Duo using \
                    goddard-agent boss script with op(#{{type: \"duo\", action: #{{type: \"report\", \
                    requestId: \"{request_id}\", text: \"the result\"}}}}). \
                    Duo decides whether the result merits speaking to the user."
                );
                let mut message = crate::model::QueuedMessage::agent(envelope, Some(session_id));
                message.id = request_id;
                self.background_coordinator(session.id, &message)?;
                self.wake_summon_queue();
                Ok(BossResult::DuoDelegated {
                    request_id,
                    boss_session_id: session.id,
                })
            }
            DuoOperation::Report { request_id, text } => {
                anyhow::ensure!(
                    caller.is_some_and(|id| self.boss.is_chat_coordinator(id)
                        && self.boss.document().chat_requests.iter().any(|request|
                            request.id == request_id && request.coordinator_session == Some(id))),
                    "only the assigned coordinator can report to Duo"
                );
                anyhow::ensure!(!text.trim().is_empty(), "Duo report requires text");
                anyhow::ensure!(
                    self.task_state
                        .lock()
                        .sessions
                        .iter()
                        .any(|session| session.id == session_id),
                    "Duo conversation is missing"
                );
                self.queue_agent_prompt(session_id,
                    format!("Boss result for Duo request {request_id}:\n\n{text}\n\nDecide whether this warrants an update to the user."),
                    caller, events)?;
                Ok(BossResult::Saved)
            }
        }
    }

    fn open_duo(
        &self,
        provider: ProviderKind,
        model: Option<String>,
        mode: RuntimeMode,
    ) -> anyhow::Result<BossResult> {
        let session_id = self.duo_session_id();
        let project_id_reserved =
            waku_protocol::duo::project_id(self.boss.identity_and_session().0.id);
        // Use the daemon's own root, including isolated test/development roots.
        let workspace = self.boss.owned_workspace()?.join("duo");
        std::fs::create_dir_all(&workspace)?;
        let mut project = Project::from_path(workspace);
        project.id = project_id_reserved;
        project.name = "Duo".into();
        project.kind = Some(waku_protocol::model::ProjectKind::Duo);
        let mut state = self.task_state.lock();
        if let Some(existing) = state
            .projects
            .iter_mut()
            .find(|entry| entry.id == project_id_reserved)
        {
            *existing = project.clone();
        } else {
            state.projects.push(project.clone());
        }
        let session = if let Some(existing) = state
            .sessions
            .iter_mut()
            .find(|session| session.id == session_id)
        {
            // Hydrate before saving any repaired metadata so a skeletal row
            // cannot overwrite its persisted transcript.
            self.task_store.hydrate(existing)?;
            existing.project_id = project_id_reserved;
            existing.workspace = SessionWorkspace::default();
            existing.archived_at = None;
            existing.title = "Duo".into();
            existing.agent_rename_allowed = false;
            existing.clone()
        } else {
            let mut session = AgentSession::new(project_id_reserved, provider);
            session.id = session_id;
            session.title = "Duo".into();
            session.agent_rename_allowed = false;
            session.model = model;
            session.runtime_mode = mode;
            state.push_session(session.clone());
            session
        };
        state.mark_session_dirty(session_id);
        self.task_store.save(&mut state)?;
        Ok(BossResult::Session {
            session: Box::new(session),
            project: Box::new(project),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duo_reopens_its_transcript_and_configuration_without_touching_boss() {
        let root = std::env::temp_dir().join(format!("duo-chat-{}", Uuid::new_v4()));
        let (backend, _) = super::super::tests::surface_test_backend(&root);
        let open = |provider, model| {
            backend
                .handle_duo_operation(
                    None,
                    DuoOperation::Open {
                        provider,
                        model,
                        mode: Default::default(),
                    },
                    &EventSink::detached(),
                )
                .unwrap()
        };
        let BossResult::Session { session, project } =
            open(ProviderKind::Codex, Some("chosen-model".into()))
        else {
            panic!("expected Duo session")
        };
        assert_eq!(session.id, backend.duo_session_id());
        assert_ne!(project.id, backend.boss.identity_and_session().0.id);
        assert!(project.path.is_dir());
        assert!(project.is_projectless());
        assert!(backend.boss.identity_and_session().1.is_none());
        // The singleton's model survives restart even before a first turn.
        let before_first_prompt = backend.task_store.load().unwrap();
        let empty = before_first_prompt
            .sessions
            .iter()
            .find(|entry| entry.id == session.id)
            .unwrap();
        assert_eq!(empty.model.as_deref(), Some("chosen-model"));
        {
            let mut state = backend.task_state.lock();
            let resident = state.session_mut(session.id).unwrap();
            resident.begin_turn("Remember this");
            resident.push_message(crate::model::MessageRole::Assistant, "I remember.");
            resident.finish_active_turn(crate::model::TurnStatus::Completed);
            backend.task_store.save(&mut state).unwrap();
        }
        // A new client/provider default does not reset Duo's own selection.
        let BossResult::Session {
            session: reopened, ..
        } = open(ProviderKind::Claude, None)
        else {
            panic!("expected Duo session")
        };
        assert_eq!(reopened.id, session.id);
        assert_eq!(reopened.provider, ProviderKind::Codex);
        assert_eq!(reopened.model.as_deref(), Some("chosen-model"));
        let mut restored = backend.task_store.load().unwrap();
        let resident = restored.session_mut(session.id).unwrap();
        backend.task_store.hydrate(resident).unwrap();
        assert!(
            resident
                .messages
                .iter()
                .any(|message| message.content == "I remember.")
        );
        assert_eq!(
            restored
                .sessions
                .iter()
                .filter(|entry| entry.id == session.id)
                .count(),
            1
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn duo_operations_enforce_the_principal_before_any_delivery() {
        let root = std::env::temp_dir().join(format!("duo-auth-{}", Uuid::new_v4()));
        let (backend, employee) = super::super::tests::surface_test_backend(&root);
        let events = EventSink::detached();
        for caller in [None, Some(employee)] {
            assert!(
                backend
                    .handle_duo_operation(
                        caller,
                        DuoOperation::Delegate {
                            prompt: "Do work".into(),
                            project_id: None,
                        },
                        &events
                    )
                    .is_err()
            );
            assert!(
                backend
                    .handle_duo_operation(
                        caller,
                        DuoOperation::Report {
                            request_id: Uuid::new_v4(),
                            text: "Done".into(),
                        },
                        &events
                    )
                    .is_err()
            );
        }
        assert!(
            backend
                .handle_duo_operation(
                    Some(employee),
                    DuoOperation::Open {
                        provider: ProviderKind::Codex,
                        model: None,
                        mode: Default::default(),
                    },
                    &events
                )
                .is_err()
        );
        assert!(backend.boss.identity_and_session().1.is_none());
        assert!(
            !backend
                .task_state
                .lock()
                .sessions
                .iter()
                .any(|entry| entry.id == backend.duo_session_id())
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn duo_delegation_and_boss_results_are_attributed_and_durable() {
        let root = std::env::temp_dir().join(format!("duo-routing-{}", Uuid::new_v4()));
        let (backend, _) = super::super::tests::surface_test_backend(&root);
        let events = EventSink::detached();
        let BossResult::Session { session: duo, .. } = backend
            .handle_duo_operation(
                None,
                DuoOperation::Open {
                    provider: ProviderKind::Codex,
                    model: None,
                    mode: Default::default(),
                },
                &events,
            )
            .unwrap()
        else {
            panic!("expected Duo session")
        };
        let BossResult::Session { session: boss, .. } = backend
            .handle_boss_operation(
                None,
                BossOperation::Open {
                    provider: ProviderKind::Codex,
                    model: None,
                    mode: Default::default(),
                },
                &events,
            )
            .unwrap()
        else {
            panic!("expected Boss session")
        };
        backend
            .agent
            .note_driver_event(duo.id, &DriverEvent::TurnStarted);
        let (project_id, selection) = {
            let state = backend.task_state.lock();
            (state.projects[0].id, state.selected_project)
        };
        let BossResult::DuoDelegated {
            request_id,
            boss_session_id,
        } = backend
            .handle_duo_operation(
                Some(duo.id),
                DuoOperation::Delegate {
                    prompt: "Do the first task".into(),
                    project_id: Some(project_id),
                },
                &events,
            )
            .unwrap()
        else {
            panic!("expected attributed delegation")
        };
        assert_eq!(boss_session_id, boss.id);
        backend
            .handle_duo_operation(
                Some(duo.id),
                DuoOperation::Delegate {
                    prompt: "A separate projectless request".into(),
                    project_id: None,
                },
                &events,
            )
            .unwrap();
        let requests = backend.boss.document().chat_requests;
        assert_eq!(requests.len(), 2);
        let coordinator = requests[0].coordinator_session.unwrap();
        assert_ne!(coordinator, boss.id);
        backend
            .handle_duo_operation(
                Some(coordinator),
                DuoOperation::Report {
                    request_id,
                    text: "The first task is done".into(),
                },
                &events,
            )
            .unwrap();

        let mut restored = backend.task_store.load().unwrap();
        assert_eq!(restored.selected_project, selection);
        let mut messages = Vec::new();
        for request in requests {
            let row = restored.session_mut(request.coordinator_session.unwrap()).unwrap();
            backend.task_store.hydrate(row).unwrap();
            assert_eq!(row.queued_messages.len(), 1);
            messages.push(row.queued_messages[0].clone());
        }
        assert!(messages[0].content.contains(&request_id.to_string()));
        assert!(messages[0].content.contains("Project context for this request:"));
        assert!(!messages[1].content.contains("Project context for this request:"));
        assert!(messages.iter().all(|message| message.source
            == waku_protocol::model::QueuedMessageSource::Agent {
                sent_by: Some(duo.id)
            }));
        let duo_row = restored.session_mut(duo.id).unwrap();
        backend.task_store.hydrate(duo_row).unwrap();
        assert_eq!(duo_row.project_id, duo.project_id);
        assert_eq!(duo_row.queued_messages.len(), 1);
        assert!(
            duo_row.queued_messages[0]
                .content
                .contains(&request_id.to_string())
        );
        assert_eq!(
            duo_row.queued_messages[0].source,
            waku_protocol::model::QueuedMessageSource::Agent {
                sent_by: Some(coordinator)
            }
        );
        assert!(backend.boss.document().employees.is_empty());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn duo_scripts_can_delegate_without_acquiring_boss_authority() {
        let root = std::env::temp_dir().join(format!("duo-script-{}", Uuid::new_v4()));
        let (backend, ordinary_task) = super::super::tests::surface_test_backend(&root);
        let events = EventSink::detached();
        let BossResult::Session { session: duo, .. } = backend
            .handle_duo_operation(
                None,
                DuoOperation::Open {
                    provider: ProviderKind::Codex,
                    model: None,
                    mode: Default::default(),
                },
                &events,
            )
            .unwrap()
        else {
            panic!("expected Duo session")
        };
        let BossResult::Session { session: boss, .. } = backend
            .handle_boss_operation(
                None,
                BossOperation::Open {
                    provider: ProviderKind::Codex,
                    model: None,
                    mode: Default::default(),
                },
                &events,
            )
            .unwrap()
        else {
            panic!("expected Boss session")
        };
        assert!(backend.boss.is_boss(boss.id));
        let script =
            r#"op(#{type: "duo", action: #{type: "delegate", prompt: "Work through Boss"}})"#;
        let BossResult::Eval { value, .. } = backend
            .handle_boss_operation(
                Some(duo.id),
                BossOperation::Eval {
                    script: script.into(),
                },
                &events,
            )
            .unwrap()
        else {
            panic!("expected script result")
        };
        assert_eq!(value["type"], "duoDelegated");
        for script in ["view()", "readFile(\"private.md\")"] {
            let result = backend.handle_boss_operation(
                Some(duo.id),
                BossOperation::Eval {
                    script: script.into(),
                },
                &events,
            );
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("Duo scripts may only delegate")
            );
        }
        assert!(
            backend
                .handle_boss_operation(
                    Some(ordinary_task),
                    BossOperation::Eval {
                        script: script.into()
                    },
                    &events
                )
                .is_err()
        );
        assert!(!backend.boss.has_boss_authority(duo.id));
        assert!(backend.boss.document().employees.is_empty());
        std::fs::remove_dir_all(root).ok();
    }
}
