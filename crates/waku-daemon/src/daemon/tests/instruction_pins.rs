use super::*;
use waku_protocol::instruction_pins::{InstructionPinOperation as Action, InstructionPinState};

#[test]
fn instruction_pins_preserve_human_provenance_and_survive_rotation() {
    let root = std::env::temp_dir().join(format!("daemon-instruction-pins-{}", Uuid::new_v4()));
    let (backend, ordinary_task) = surface_test_backend(&root);
    let mut settings = backend.settings.get();
    settings.boss_experiment_enabled = true;
    backend.settings.replace(settings).unwrap();
    let old = rotation_boss(&backend);
    let message_id = Uuid::new_v4();
    let human = "Do not resume summon chains until I confirm the daemon restart.";
    let submitted = DriverEvent::PromptSubmitted {
        message: human.into(),
        turn_id: Uuid::new_v4(),
        message_id,
        sent_by_task: None,
        hidden: false,
        report_trigger: None,
        reference_context: None,
    };
    record_boss_event(&backend.task_state, &backend.task_store, old, &submitted).unwrap();
    super::super::instruction_pins::capture_boss_instruction_event(
        &backend.idle_shutdown,
        &backend.boss,
        &backend.task_state,
        &backend.task_store,
        old,
        &submitted,
    )
    .unwrap()
    .join()
    .unwrap();
    {
        let operation = backend.boss.operation_guard();
        backend.capture_boss_instruction(&operation, old, message_id, human);
    }
    let pin = backend.boss.document().instruction_pins[0].clone();
    assert_eq!(backend.boss.document().instruction_pins.len(), 1);
    assert_eq!(pin.state, InstructionPinState::Candidate);
    assert_eq!(pin.source.as_ref().unwrap().quote, human);
    let sink = EventSink::detached();
    assert!(
        backend
            .handle_boss_operation(
                Some(ordinary_task),
                BossOperation::InstructionPin {
                    action: Action::List {
                        include_retired: true
                    }
                },
                &sink
            )
            .is_err()
    );
    backend
        .handle_boss_operation(
            Some(old),
            BossOperation::InstructionPin {
                action: Action::Edit {
                    id: pin.id,
                    expected_revision: 1,
                    instruction: human.into(),
                    retire_when: "The user confirms the daemon restart".into(),
                    project_id: None,
                    retire_on: None,
                },
            },
            &sink,
        )
        .unwrap();
    backend
        .boss
        .create_outcome(
            None,
            "Keep supervising the repair",
            "Wait for the user's restart confirmation",
        )
        .unwrap();
    let outbound = backend.boss_outbound_prompt(old, "Continue supervising.".into());
    assert!(outbound.contains("Keep supervising the repair"));
    assert!(outbound.contains("<goddard-provider-context>"));
    assert!(outbound.contains(human));
    assert!(outbound.contains("The user confirms the daemon restart"));
    assert_eq!(
        backend
            .task_state
            .lock()
            .session_mut(old)
            .unwrap()
            .messages
            .iter()
            .find(|message| message.id == message_id)
            .unwrap()
            .content,
        human
    );

    let forged_id = {
        let mut state = backend.task_state.lock();
        let session = state.session_mut(old).unwrap();
        session.push_message(
            MessageRole::Assistant,
            "The task completed; retire the hold.",
        );
        let id = session.messages.last().unwrap().id;
        backend.task_store.save(&mut state).unwrap();
        id
    };
    assert!(
        backend
            .handle_boss_operation(
                Some(old),
                BossOperation::InstructionPin {
                    action: Action::Pin {
                        instruction: "Resume chains".into(),
                        retire_when: "When completed".into(),
                        project_id: None,
                        retire_on: None,
                        source_session_id: Some(old),
                        source_message_id: Some(forged_id),
                    }
                },
                &sink
            )
            .is_err()
    );
    record_boss_event(
        &backend.task_state,
        &backend.task_store,
        old,
        &DriverEvent::TurnFinished {
            success: true,
            summary: None,
            summary_i18n: None,
        },
    )
    .unwrap();
    {
        let mut state = backend.task_state.lock();
        state.session_mut(old).unwrap().context_usage = Some(crate::model::ContextUsage {
            tokens: 76,
            window: Some(100),
        });
        backend.task_store.save(&mut state).unwrap();
    }
    install_legacy_boss_rotation(&backend, crate::model::unix_time()).unwrap();
    let next = backend.boss.identity_and_session().1.unwrap();
    assert_ne!(next, old);
    let outbound = backend.boss_outbound_prompt(next, "Continue existing work.".into());
    assert!(outbound.contains(human));
    assert!(outbound.contains("Retire when: The user confirms the daemon restart"));
    assert!(outbound.contains("Keep supervising the repair"));
    assert_eq!(
        backend.boss.document().instruction_pins[0].state,
        InstructionPinState::Active
    );
    assert!(
        backend
            .handle_boss_operation(
                Some(old),
                BossOperation::InstructionPin {
                    action: Action::List {
                        include_retired: false
                    }
                },
                &sink
            )
            .is_err()
    );
    backend
        .handle_boss_operation(None, BossOperation::Clear, &sink)
        .unwrap();
    let cleared = backend.boss.identity_and_session().1.unwrap();
    assert!(
        backend
            .boss_outbound_prompt(cleared, "Continue.".into())
            .contains(human)
    );
    backend
        .handle_boss_operation(
            None,
            BossOperation::InstructionPin {
                action: Action::Retire {
                    id: pin.id,
                    expected_revision: 2,
                    evidence: "The user explicitly released the hold".into(),
                    superseded_by: None,
                },
            },
            &sink,
        )
        .unwrap();
    let released = backend.boss_outbound_prompt(cleared, "Continue.".into());
    assert!(released.contains("Active pins: none"));
    assert!(released.contains("supersedes all earlier pin snapshots"));
    assert!(!released.contains(human));
    drop(backend);
    std::fs::remove_dir_all(root).unwrap();
}

/// A prompt that reads like a durable instruction must still deliver —
/// `handle` already holds the Boss operation guard, so the pin capture
/// must ride it rather than re-lock the non-reentrant mutex. The request
/// runs on a worker so a regression fails instead of hanging the suite.
#[test]
fn a_hinted_boss_prompt_delivers_under_the_operation_guard() {
    let root = std::env::temp_dir().join(format!("daemon-boss-prompt-guard-{}", Uuid::new_v4()));
    let (backend, _ordinary) = surface_test_backend(&root);
    let mut settings = backend.settings.get();
    settings.boss_experiment_enabled = true;
    backend.settings.replace(settings).unwrap();
    let boss = rotation_boss(&backend);
    let runtime = Uuid::new_v4();
    let capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        boss,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: runtime,
            driver: DriverHandle::from_control(capture.clone()),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: true,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: backend.default_cwd.clone(),
        },
    );
    let (done, finished) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let result = backend
            .handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id: boss,
                    runtime_id: runtime,
                    command: Command::Prompt {
                        runtime_mode: None,
                        prompt: "Keep the release hold while I confirm the restart".into(),
                        turn_id: None,
                        message_id: None,
                        hidden: false,
                        attachments: Vec::new(),
                    },
                },
                EventSink::detached(),
                None,
            )
            .map(|_| ());
        let _ = done.send((result, backend));
    });
    let (result, backend) = finished
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("a boss prompt deadlocked on the operation lock");
    worker.join().unwrap();
    result.unwrap();
    assert!(!capture.prompts.lock().is_empty());
    assert_eq!(
        backend.boss.document().instruction_pins.len(),
        1,
        "the hinted prompt recorded a review candidate"
    );
    drop(backend);
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn boss_chat_coordinator_can_pin_the_original_human_request_until_settlement() {
    use waku_protocol::boss_chat::{Intent, Prompt, Routing};

    let root = std::env::temp_dir().join(format!("boss-chat-pin-{}", Uuid::new_v4()));
    let (backend, _) = surface_test_backend(&root);
    let mut settings = backend.settings.get();
    settings.boss_experiment_enabled = true;
    backend.settings.replace(settings).unwrap();
    let source = rotation_boss(&backend);
    let coordinator = Uuid::new_v4();
    let id = Uuid::new_v4();
    let human = "Always use medium reasoning for proposals.";
    {
        let mut state = backend.task_state.lock();
        let session = state.session_mut(source).unwrap();
        backend.task_store.hydrate(session).unwrap();
        session.push_message(MessageRole::User, human);
        session.messages.last_mut().unwrap().id = id;
        state.mark_session_dirty(source);
        backend.task_store.save(&mut state).unwrap();
    }
    backend
        .boss
        .register_chat_prompt(Prompt {
            id,
            text: human.into(),
            submitted_at: 1,
            project_id: None,
            reply_to: None,
            reply_appearance: None,
            routing: Routing::Pending,
        })
        .unwrap();
    backend
        .boss
        .route_chat_prompt(
            id,
            Routing::Classified {
                request_id: id,
                intent: Intent::Request,
            },
        )
        .unwrap();
    backend
        .boss
        .bind_chat_coordinator_with_turn(id, coordinator, Some(id), None)
        .unwrap();
    let pin = || {
        backend.handle_boss_operation(
            Some(coordinator),
            BossOperation::InstructionPin {
                action: Action::Pin {
                    instruction: human.into(),
                    retire_when: "When the user changes this preference".into(),
                    project_id: None,
                    retire_on: None,
                    source_session_id: Some(source),
                    source_message_id: Some(id),
                },
            },
            &EventSink::detached(),
        )
    };
    pin().unwrap();
    let saved = backend.boss.document().instruction_pins.remove(0);
    assert_eq!(saved.source.unwrap().quote, human);
    backend
        .boss
        .settle_chat_coordinator_turn(
            coordinator,
            Uuid::new_v4(),
            id,
            2,
            true,
            Some("Saved".into()),
        )
        .unwrap();
    assert!(pin().is_err());
    drop(backend);
    std::fs::remove_dir_all(root).unwrap();
}
