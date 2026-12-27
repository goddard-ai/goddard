use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use serde_json::Value;
use uuid::Uuid;
use waku_protocol::boss_chat::{Intent, Prompt, Routing};

use crate::daemon::{DaemonSettingsStore, EventSink, tests::surface_test_backend};
use crate::model::{ProviderKind, RuntimeMode};

#[test]
fn boss_chat_questions_and_requests_keep_the_same_coordinator_authority() {
    for intent in [Intent::Question, Intent::Request] {
        let provider = ProviderKind::default();
        let root = std::env::temp_dir().join(format!("boss-chat-provider-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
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
            reply_excerpt: None,
            full_access_source: None,
            routing: Routing::Pending,
        };
        if intent == Intent::Request {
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
            assert!(Instant::now() < deadline, "missing turn/start for {intent:?}");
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
        assert_eq!(thread["sandbox"], "danger-full-access");
        assert_eq!(turn["sandboxPolicy"]["type"], "dangerFullAccess");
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
            assert!(chat.messages.iter().all(|message| message.id != prompt.id));
        }
        assert_eq!(
            backend.boss.document().chat_timeline.messages[&prompt.id].content,
            prompt.text
        );
        assert!(backend.boss.can_manage_instruction_pins(coordinator));
        assert!(!backend.boss.can_manage_instruction_pins(Uuid::new_v4()));
        drop(backend.remove_runtime(coordinator, None, true));
        drop(backend);
        std::fs::remove_dir_all(root).unwrap();
    }
}
