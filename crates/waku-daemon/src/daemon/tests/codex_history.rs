use super::*;

#[test]
fn codex_history_refresh_reads_cli_turns_persists_once_and_can_update_a_stale_window() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("codex-history-refresh-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let native = root.join("codex");
    std::fs::write(&native, r#"#!/usr/bin/env python3
import json, sys, time
from pathlib import Path
for line in sys.stdin:
    request = json.loads(line)
    if request.get('method') == 'initialize':
        print(json.dumps({'id': request['id'], 'result': {}}), flush=True)
    elif request.get('method') == 'thread/read':
        if Path(__file__).with_suffix('.hold').exists():
            Path(__file__).with_suffix('.entered').write_text('ready')
            while not Path(__file__).with_suffix('.release').exists():
                time.sleep(0.01)
        assert request['params'] == {'threadId': 'shared-thread', 'includeTurns': True}
        print(json.dumps({'id': request['id'], 'result': {'thread': {'turns': json.loads(Path(__file__).with_suffix('.json').read_text())}}}), flush=True)
"#).unwrap();
    std::fs::set_permissions(&native, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut settings = backend.settings.get();
    settings
        .provider_binary_overrides
        .insert(ProviderKind::Codex, native.display().to_string());
    backend.settings.replace(settings).unwrap();
    let original_message_id;
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|s| s.id == session_id)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        session.provider = ProviderKind::Codex;
        session.provider_cursor = Some(ProviderResumeCursor::Codex {
            thread_id: "shared-thread".into(),
        });
        session.turns[0].provider_turn_started = true;
        original_message_id = session.messages[0].id;
        state.mark_session_dirty(session_id);
        backend.task_store.save(&mut state).unwrap();
    }
    let native_turn = |prompt: &str| {
        json!({
            "id": Uuid::new_v4(), "status": "completed", "startedAt": 10, "completedAt": 11,
            "items": [{"type": "userMessage", "content": [{"type": "text", "text": prompt}]},
                {"type": "agentMessage", "text": "native answer"}]
        })
    };
    // The CLI's persisted history gains a turn while Goddard keeps its saved copy.
    let mut turns = vec![native_turn("seed")];
    std::fs::write(
        native.with_extension("json"),
        serde_json::to_vec(&turns).unwrap(),
    )
    .unwrap();
    let refresh = |windowed| {
        backend
            .handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id,
                    runtime_id: Uuid::nil(),
                    command: Command::RefreshSessionHistory { windowed },
                },
                EventSink::detached(),
                None,
            )
            .unwrap()
    };
    refresh(false);
    turns.push(native_turn("sent from CLI"));
    std::fs::write(
        native.with_extension("json"),
        serde_json::to_vec(&turns).unwrap(),
    )
    .unwrap();
    // A refresh that started before rewind must not publish a provider suffix
    // while rewind owns the snapshot, even if the history still looks current.
    std::fs::write(native.with_extension("hold"), "hold").unwrap();
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| refresh(true));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !native.with_extension("entered").exists() && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        let entered = native.with_extension("entered").exists();
        let reservation = {
            let _state = backend.task_state.lock();
            backend
                .runtime_lifecycles
                .reserve_rewind(session_id)
                .unwrap()
        };
        let refused = backend.handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id,
                runtime_id: Uuid::nil(),
                command: Command::RefreshSessionHistory { windowed: false },
            },
            EventSink::detached(),
            None,
        );
        std::fs::write(native.with_extension("release"), "release").unwrap();
        let response = worker.join().unwrap();
        assert!(entered, "provider did not enter the controlled read");
        assert!(refused.unwrap_err().to_string().contains("rewinding"));
        assert!(
            matches!(response, ResponsePayload::ProviderSessionHistory { history, .. } if history.turns.is_empty())
        );
        assert_eq!(
            backend
                .task_store
                .load_session_detail(session_id)
                .unwrap()
                .unwrap()
                .turns
                .len(),
            1
        );
        drop(reservation);
    });
    std::fs::remove_file(native.with_extension("hold")).unwrap();
    std::fs::remove_file(native.with_extension("release")).unwrap();
    std::fs::remove_file(native.with_extension("entered")).unwrap();
    for _ in 0..2 {
        let ResponsePayload::ProviderSessionHistory { history, .. } = refresh(false) else {
            panic!("expected refreshed history")
        };
        // The second response still serves a window behind the daemon's copy.
        assert_eq!(history.turns.len(), 2);
        let mut client = backend
            .task_store
            .load_session_detail(session_id)
            .unwrap()
            .unwrap();
        if waku_protocol::provider_session::append_codex_history(&mut client, &history) {
            backend
                .handle(
                    Request {
                        request_id: Uuid::new_v4(),
                        session_id,
                        runtime_id: Uuid::nil(),
                        command: Command::SaveTaskState {
                            projects: vec![],
                            live_session_ids: vec![session_id],
                            sessions: vec![client],
                            session_tails: vec![],
                        },
                    },
                    EventSink::detached(),
                    None,
                )
                .unwrap();
        }
        let stored = backend
            .task_store
            .load_session_detail(session_id)
            .unwrap()
            .unwrap();
        assert_eq!(stored.turns.len(), 2);
        assert_eq!(stored.messages.len(), 3);
        assert_eq!(stored.messages[0].id, original_message_id);
        assert_eq!(stored.messages[1].content, "sent from CLI");
    }
    use waku_protocol::transcript::{TranscriptCursor, TranscriptWindowTarget};
    let page = backend
        .task_store
        .read_transcript_window(session_id, &TranscriptWindowTarget::Latest, 8, 4096, None)
        .unwrap()
        .unwrap();
    let last = page.entries.last().unwrap();
    let cursor = TranscriptCursor {
        seq: last.seq,
        entry_id: last.entry_id(),
    };
    turns.push(native_turn("later CLI turn"));
    std::fs::write(
        native.with_extension("json"),
        serde_json::to_vec(&turns).unwrap(),
    )
    .unwrap();
    backend
        .task_state
        .lock()
        .session_mut(session_id)
        .unwrap()
        .release_transcript();
    assert!(matches!(refresh(true), ResponsePayload::Ack));
    assert!(matches!(
        refresh(true),
        ResponsePayload::ProviderSessionHistory { history, .. } if history.turns.is_empty()
    ));
    let appended = backend
        .task_store
        .read_transcript_window(
            session_id,
            &TranscriptWindowTarget::After { cursor },
            8,
            4096,
            None,
        )
        .unwrap()
        .unwrap();
    assert_eq!(appended.entries.len(), 2);
    assert_eq!(appended.message_count, 5);
    // Failed provider reads leave the persisted transcript intact.
    std::fs::write(native.with_extension("json"), "invalid json").unwrap();
    assert!(
        backend
            .handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id,
                    runtime_id: Uuid::nil(),
                    command: Command::RefreshSessionHistory { windowed: false },
                },
                EventSink::detached(),
                None
            )
            .is_err()
    );
    assert_eq!(
        backend
            .task_store
            .load_session_detail(session_id)
            .unwrap()
            .unwrap()
            .messages
            .len(),
        5
    );
    drop(backend);
    std::fs::remove_dir_all(root).unwrap();
}
