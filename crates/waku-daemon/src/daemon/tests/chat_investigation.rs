use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use serde_json::Value;
use uuid::Uuid;
use waku_protocol::boss_chat::{Intent, Prompt, Routing};

use crate::daemon::{DaemonSettingsStore, EventSink, tests::surface_test_backend};
use crate::model::{ProviderKind, RuntimeMode};

#[test]
fn boss_chat_investigation_requires_provider_confirmation_before_dispatch() {
    for (provider, case, expected_error) in [
        (ProviderKind::Pi, "", Some("cannot enforce read-only")),
        (ProviderKind::OpenCode, "", Some("cannot enforce read-only")),
        (ProviderKind::default(), "mcp", Some("MCP servers")),
        (ProviderKind::default(), "unsafe", Some("read-only sandbox")),
        (ProviderKind::default(), "", None),
        (ProviderKind::default(), "normal", None),
    ] {
        let root = std::env::temp_dir().join(format!("boss-chat-provider-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        if !case.is_empty() {
            std::fs::write(root.join(case), "").unwrap();
        }
        let binary = root.join("provider");
        std::fs::write(&binary, include_str!("fixtures/boss_chat_investigation.py")).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let store = DaemonSettingsStore::open(root.join("settings.json")).unwrap();
        let mut settings = store.get();
        settings.boss_experiment_enabled = true;
        settings.eval = None;
        settings
            .provider_binary_overrides
            .insert(provider, binary.display().to_string());
        store.replace(settings).unwrap();

        let (mut backend, source) = surface_test_backend(&root);
        backend.set_daemon_address("http://127.0.0.1:1".into());
        backend.runtime_test_cli = Some("/usr/bin/true".into());
        backend.boss.set_session_id(source).unwrap();
        {
            let mut state = backend.task_state.lock();
            let template = state.session_mut(source).unwrap();
            template.provider = provider;
            template.runtime_mode = RuntimeMode::FullAccess;
            state.mark_session_dirty(source);
            backend.task_store.save(&mut state).unwrap();
        }
        let prompt = Prompt {
            id: Uuid::new_v4(),
            text: "Investigate this independently".into(),
            submitted_at: 0,
            project_id: None,
            reply_to: None,
            reply_appearance: None,
            routing: Routing::Pending,
        };
        if case == "normal" {
            backend.boss.register_chat_prompt(prompt.clone()).unwrap();
            backend
                .boss
                .route_chat_prompt(
                    prompt.id,
                    Routing::Classified {
                        request_id: prompt.id,
                        intent: Intent::Request,
                    },
                )
                .unwrap();
        }
        let submitted =
            backend.submit_chat_prompt(prompt.clone(), None, Vec::new(), &EventSink::detached());
        match expected_error {
            Some(expected) => {
                let error = submitted.unwrap_err().to_string();
                assert!(error.contains(expected), "{provider:?} {case}: {error}");
                assert!(!root.join("turn").exists());
                if provider != ProviderKind::Codex {
                    assert!(!root.join("started").exists());
                }
                if case == "mcp" {
                    assert!(!root.join("thread").exists());
                }
            }
            None => {
                let intent = if case == "normal" {
                    Intent::Request
                } else {
                    Intent::Question
                };
                assert_eq!(
                    submitted.unwrap(),
                    Routing::Classified {
                        request_id: prompt.id,
                        intent
                    }
                );
                let deadline = Instant::now() + Duration::from_secs(5);
                let turn: Value = loop {
                    if let Ok(bytes) = std::fs::read(root.join("turn"))
                        && let Ok(turn) = serde_json::from_slice(&bytes)
                    {
                        break turn;
                    }
                    assert!(Instant::now() < deadline, "missing turn/start for {case}");
                    std::thread::sleep(Duration::from_millis(10));
                };
                let thread: Value =
                    serde_json::from_slice(&std::fs::read(root.join("thread")).unwrap()).unwrap();
                assert_eq!(turn["approvalPolicy"], "never");
                assert!(
                    turn["input"][0]["text"]
                        .as_str()
                        .unwrap()
                        .ends_with(&prompt.text)
                );
                if case == "normal" {
                    assert_eq!(thread["sandbox"], "danger-full-access");
                    assert_eq!(turn["sandboxPolicy"]["type"], "dangerFullAccess");
                } else {
                    assert_eq!(thread["sandbox"], "read-only");
                    assert_eq!(turn["sandboxPolicy"]["type"], "readOnly");
                }
            }
        }
        let coordinator = backend
            .boss
            .document()
            .chat_requests
            .iter()
            .find(|request| request.id == prompt.id)
            .unwrap()
            .coordinator_session
            .unwrap();
        {
            let mut state = backend.task_state.lock();
            let chat = state.session_mut(source).unwrap();
            backend.task_store.hydrate(chat).unwrap();
            assert!(
                chat.messages
                    .iter()
                    .any(|message| { message.id == prompt.id && message.content == prompt.text })
            );
            if expected_error.is_some() {
                let target = state.session_mut(coordinator).unwrap();
                backend.task_store.hydrate(target).unwrap();
                assert!(
                    !target
                        .queued_messages
                        .iter()
                        .any(|message| message.id == prompt.id)
                );
                assert!(
                    !target
                        .messages
                        .iter()
                        .any(|message| message.id == prompt.id)
                );
            }
        }
        assert_eq!(backend.boss.can_manage_instruction_pins(coordinator), case == "normal");
        assert!(!backend.boss.can_manage_instruction_pins(Uuid::new_v4()));
        if expected_error.is_some() {
            assert_eq!(
                backend.boss.chat_prompt_status(prompt.id),
                Some(waku_protocol::boss_chat::RequestStatus::Failed)
            );
            assert!(!backend.agent.has_queued(coordinator));
            assert!(backend.boss.document().chat_events.iter().any(|event| {
                event.parent_id == Some(prompt.id)
                    && matches!(&event.content, waku_protocol::boss_chat::EventContent::Outcome { text } if text.contains("retry"))
            }));
        }
        drop(backend.remove_runtime(coordinator, None, true));
        drop(backend);
        std::fs::remove_dir_all(root).unwrap();
    }
}
