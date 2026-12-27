use super::*;
use waku_protocol::instruction_pins::{InstructionPinOperation as Action, InstructionPinState};

#[test]
fn instruction_pins_preserve_human_provenance_and_survive_clear() {
    let root = std::env::temp_dir().join(format!("daemon-instruction-pins-{}", Uuid::new_v4()));
    let (backend, ordinary_task) = surface_test_backend(&root);
    let mut settings = backend.settings.get();
    settings.boss_experiment_enabled = true;
    backend.settings.replace(settings).unwrap();
    let old = open_test_boss(&backend);
    let message_id = Uuid::new_v4();
    let human = "Do not resume summon chains until I confirm the daemon restart.";
    let mut message = crate::model::Message::new(MessageRole::User, human);
    message.id = message_id;
    backend.boss.accept_chat_submission(waku_protocol::boss_chat::Prompt {
        id: message_id, text: human.into(), submitted_at: 1, project_id: None,
        reply_to: None, reply_appearance: None, reply_excerpt: None, full_access_source: None, routing: waku_protocol::boss_chat::Routing::Pending,
    }, old, message).unwrap();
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
    let unconfirmed = backend.boss_outbound_prompt(old, "Continue supervising.".into());
    assert!(!unconfirmed.contains(human));
    let activate = || Action::Activate {
        id: pin.id,
        expected_revision: 2,
        instruction: human.into(),
        retire_when: "The user confirms the daemon restart".into(),
        project_id: None,
        all_projects: Some(true),
        retire_on: None,
    };
    assert!(backend.handle_boss_operation(
        Some(old), BossOperation::InstructionPin { action: activate() }, &sink,
    ).is_err());
    backend.handle_boss_operation(
        None, BossOperation::InstructionPin { action: activate() }, &sink,
    ).unwrap();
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
    assert_eq!(backend.boss.document().chat_timeline.messages[&message_id].content, human);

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
                        all_projects: Some(true),
                        retire_on: None,
                        source_session_id: Some(old),
                        source_message_id: Some(forged_id),
                    }
                },
                &sink
            )
            .is_err()
    );
    backend.clear_boss_chat().unwrap();
    let next = backend.boss.identity_and_session().1.unwrap();
    assert_eq!(next, old);
    let outbound = backend.boss_outbound_prompt(next, "Continue existing work.".into());
    assert!(outbound.contains(human));
    assert!(outbound.contains("Retire when: The user confirms the daemon restart"));
    assert!(outbound.contains("Keep supervising the repair"));
    assert_eq!(
        backend.boss.document().instruction_pins[0].state,
        InstructionPinState::Active
    );
    assert!(backend.ensure_coordinator_available(old).is_err());
    backend
        .handle_boss_operation(None, BossOperation::Clear, &sink)
        .unwrap();
    let cleared = backend.boss.identity_and_session().1.unwrap();
    assert!(
        backend
            .boss_outbound_prompt(cleared, "Continue.".into())
            .contains(human)
    );
    assert!(
        backend.handle_boss_operation(
            Some(cleared),
            BossOperation::InstructionPin {
                action: Action::Pin {
                    instruction: "Another pin using the cleared message".into(),
                    retire_when: "The user releases it".into(),
                    project_id: None,
                    all_projects: Some(true),
                    retire_on: None,
                    source_session_id: Some(cleared),
                    source_message_id: Some(message_id),
                },
            },
            &sink,
        ).is_err()
    );
    backend
        .handle_boss_operation(
            None,
            BossOperation::InstructionPin {
                action: Action::Retire {
                    id: pin.id,
                    expected_revision: 3,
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
#[test]
fn a_hinted_boss_prompt_creates_a_review_candidate_at_intake() {
    let root = std::env::temp_dir().join(format!("daemon-boss-prompt-guard-{}", Uuid::new_v4()));
    let (backend, _ordinary) = surface_test_backend(&root);
    let mut settings = backend.settings.get();
    settings.boss_experiment_enabled = true;
    backend.settings.replace(settings).unwrap();
    open_test_boss(&backend);
    let prompt = waku_protocol::boss_chat::Prompt {
        id: Uuid::new_v4(),
        text: "Keep the release hold while I confirm the restart".into(),
        submitted_at: 0,
        project_id: None,
        reply_to: None,
        reply_appearance: None,
        reply_excerpt: None,
        full_access_source: None,
        routing: waku_protocol::boss_chat::Routing::Pending,
    };
    let _ = backend.submit_chat_prompt(prompt.clone(), None, Vec::new(), &EventSink::detached());
    assert!(backend.boss.accepted_chat_submission(prompt.id).is_some());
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
    let source = open_test_boss(&backend);
    let coordinator = Uuid::new_v4();
    let id = Uuid::new_v4();
    let human = "Always use medium reasoning for proposals.";
    let mut message = crate::model::Message::new(MessageRole::User, human);
    message.id = id;
    backend.boss.accept_chat_submission(Prompt {
            id,
            text: human.into(),
            submitted_at: 1,
            project_id: None,
            reply_to: None,
            reply_appearance: None,
            reply_excerpt: None,
            full_access_source: None,
            routing: Routing::Pending,
        }, source, message)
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
                    all_projects: Some(true),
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
