use super::*;
use crate::daemon::lifecycle::CheckpointKind;
use std::os::unix::fs::PermissionsExt as _;

#[test]
fn deferred_checkpoint_start_keeps_rewind_and_history_fences() {
    let root = std::env::temp_dir().join(format!("checkpoint-admission-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let backend = Arc::new(backend);
    let cwd = root.join("repo");
    let mut first = backend
        .clone()
        .prepare_turn_checkpoint(&cwd, session_id, 1, CheckpointKind::Start(Some(0)))
        .unwrap();
    let claim = (first.poll)(true).unwrap().expect("free worktree");
    let mut waiting = backend
        .clone()
        .prepare_turn_checkpoint(&cwd, session_id, 1, CheckpointKind::Start(Some(0)))
        .unwrap();
    assert!((waiting.poll)(true).unwrap().is_none());
    drop(claim);

    let lane = backend.checkpoint_capture_lane(&cwd).unwrap();
    {
        let _rewind = lane.preempt();
        let error = (waiting.poll)(true).err().expect("rewind cancels the waiter");
        assert!(error.to_string().contains("superseded"));
    }

    let mut stale = backend
        .prepare_turn_checkpoint(&cwd, session_id, 1, CheckpointKind::Start(Some(u64::MAX)))
        .unwrap();
    let execute = (stale.poll)(true).unwrap().expect("rewind released the worktree");
    let error = execute().unwrap_err();
    assert!(error.to_string().contains("obsolete task history"));
    drop((first, waiting, stale));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn deferred_end_checkpoint_cannot_bind_to_a_replaced_turn() {
    let root = std::env::temp_dir().join(format!("checkpoint-end-admission-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let backend = Arc::new(backend);
    let cwd = root.join("repo");
    let mut holder = backend
        .clone()
        .prepare_turn_checkpoint(&cwd, session_id, 1, CheckpointKind::Start(Some(0)))
        .unwrap();
    let claim = (holder.poll)(true).unwrap().expect("free worktree");
    let mut waiting = backend
        .clone()
        .prepare_turn_checkpoint(
            &cwd,
            session_id,
            1,
            CheckpointKind::End {
                untouched: false,
                identity: None,
            },
        )
        .unwrap();
    assert!((waiting.poll)(false).unwrap().is_none());

    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|s| s.id == session_id)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        session.turns[0].id = Uuid::new_v4();
    }
    drop(claim);
    let execute = (waiting.poll)(true).unwrap().expect("free worktree");
    let error = execute().unwrap_err();
    assert!(error.to_string().contains("obsolete task history"));
    drop((holder, waiting, backend));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn ending_checkpoint_returns_the_saved_result_for_a_cold_task() {
    let root = std::env::temp_dir().join(format!("checkpoint-end-cold-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let cwd = root.join("repo");
    assert!(!backend.task_state.lock().sessions[0].detail_loaded);

    let checkpoint = backend
        .capture_turn_checkpoint(cwd.clone(), session_id, 1, false, None)
        .unwrap();
    assert_eq!(checkpoint.status, CheckpointStatus::Unavailable);
    assert_eq!(
        backend.task_store.load_turn_checkpoint(session_id, 1).unwrap(),
        Some(checkpoint.clone())
    );
    assert!(!backend.task_state.lock().sessions[0].detail_loaded);
    assert_eq!(
        backend
            .capture_turn_checkpoint(cwd, session_id, 1, false, None)
            .unwrap(),
        checkpoint
    );
    drop(backend);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn rewind_to_beginning_keeps_the_task_and_options_after_reload() {
    let root = std::env::temp_dir().join(format!("rewind-persistence-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let repo = root.join("repo");
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "user.name=Goddard Tests",
                "-c",
                "user.email=waku@example.com",
            ])
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "--quiet"]);
    std::fs::write(repo.join("fixture.txt"), "before the first message\n").unwrap();
    git(&["add", "fixture.txt"]);
    git(&["commit", "--quiet", "-m", "fixture"]);
    crate::checkpoint::capture_ref(&repo, &crate::checkpoint::turn_start_ref(session_id, 1))
        .unwrap();
    std::fs::write(
        repo.join("fixture.txt"),
        "unsaved changes after the message\n",
    )
    .unwrap();

    let binary = root.join("claude");
    std::fs::write(&binary, "#!/bin/sh\necho '2.0.0 (Claude Code)'\n").unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut settings = backend.settings.get();
    settings
        .provider_binary_overrides
        .insert(ProviderKind::Claude, binary.to_string_lossy().into_owned());
    backend.settings.replace(settings).unwrap();
    let pending_receipt =
        crate::model::Message::new(crate::model::MessageRole::System, "landing pending");
    let removed_message =
        crate::model::Message::new(crate::model::MessageRole::System, "removed during rewind");
    let (old_projection, old_batch) = {
        let mut state = backend.task_state.lock();
        let source = state
            .sessions
            .iter_mut()
            .find(|s| s.id == session_id)
            .unwrap();
        backend.task_store.hydrate(source).unwrap();
        source.provider = ProviderKind::Claude;
        source.provider_cursor = Some(ProviderResumeCursor::Claude {
            session_id: Uuid::new_v4().to_string(),
            resume_at: None,
        });
        source.provider_session_id = Some("legacy-history-must-not-return".into());
        source.title = "Keep this task".into();
        source.model = Some("claude-sonnet-4-6".into());
        source.reasoning_effort = Some("medium".into());
        source.turns[0].provider_turn_started = true;
        source.messages.push(pending_receipt.clone());
        source.messages.push(removed_message.clone());
        source
            .transcript_blocks
            .push(crate::model::TranscriptBlock {
                after_message: source.messages.len(),
                turn_id: None,
                activities: Vec::new(),
            });
        state.mark_session_dirty(session_id);
        backend.task_store.save(&mut state).unwrap();
        let projection = state
            .sessions
            .iter()
            .find(|s| s.id == session_id)
            .unwrap()
            .clone();
        state.mark_session_dirty(session_id);
        let batch = backend.task_store.save_batch(&mut state);
        (projection, batch)
    };
    let lane = backend.checkpoint_capture_lane(&repo).unwrap();
    let hold = lane.preempt();
    let queued = crate::model::QueuedMessage::new("queued during rewind");
    let receipt =
        crate::model::Message::new(crate::model::MessageRole::System, "landing during rewind");
    let (rewound, _) = std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            backend
                .rewind_session_to_message(
                    session_id,
                    1,
                    Some(super::super::response_ops::RewindExpectation {
                        turn_id: old_projection.turns[0].id,
                        tip_turn_id: old_projection.turns.last().unwrap().id,
                        history_generation: old_projection.history_generation,
                        metadata_revision: old_projection.metadata_revision,
                        provider: old_projection.provider,
                        cwd: repo.clone(),
                        message: old_projection
                            .messages
                            .iter()
                            .find(|message| message.role == crate::model::MessageRole::User)
                            .unwrap()
                            .clone(),
                    }),
                    Uuid::nil(),
                    &crate::server::RuntimeCancellation::default(),
                )
                .unwrap()
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut reserved = false;
        while std::time::Instant::now() < deadline {
            if backend
                .runtime_lifecycles
                .rewinding
                .lock()
                .contains(&session_id)
            {
                reserved = true;
                break;
            }
            std::thread::yield_now();
        }
        if !reserved {
            drop(hold);
            let _ = worker.join();
            panic!("rewind did not reach the checkpoint lane");
        }
        {
            let mut state = backend.task_state.lock();
            let task = state
                .sessions
                .iter_mut()
                .find(|task| task.id == session_id)
                .unwrap();
            task.queued_messages.push(queued.clone());
            task.messages
                .retain(|message| message.id != removed_message.id);
            task.record_landing();
            task.landed_at = Some(42);
        }
        let saved = backend.save_landing_receipt(
            session_id,
            old_projection.history_generation,
            receipt.clone(),
            false,
        );
        let mut settled = pending_receipt.clone();
        settled.content = "landed during rewind".into();
        let settled_result = backend.save_landing_receipt(
            session_id,
            old_projection.history_generation,
            settled,
            true,
        );
        drop(hold);
        let result = worker.join().unwrap();
        saved.unwrap();
        settled_result.unwrap();
        result
    });
    assert!(
        rewound
            .queued_messages
            .iter()
            .any(|item| item.id == queued.id)
    );
    assert!(rewound.messages.iter().any(|item| item.id == receipt.id));
    assert!(
        rewound
            .messages
            .iter()
            .any(|item| item.id == pending_receipt.id && item.content == "landed during rewind")
    );
    assert!(
        !rewound
            .messages
            .iter()
            .any(|message| message.id == removed_message.id)
    );
    let retained_original_turnless = old_projection
        .messages
        .iter()
        .filter(|message| message.turn_id.is_none() && message.id != removed_message.id)
        .count();
    assert_eq!(
        rewound.transcript_blocks.last().unwrap().after_message,
        retained_original_turnless
    );
    assert!(rewound.last_work_landed());
    assert_eq!(rewound.landed_at, Some(42));
    assert!(rewound.turns.is_empty() && rewound.provider_cursor.is_none());
    assert!(rewound.provider_session_id.is_none());
    assert_eq!(rewound.history_generation, 1);
    // Simulate both an old client projection arriving after the successful
    // rewind and a write prepared before it that reaches SQLite afterward.
    for generation in [0, 999] {
        let mut stale = old_projection.clone();
        stale.history_generation = generation;
        stale.updated_at = rewound.updated_at + 1;
        let reply = backend
            .handle(
                waku_protocol::Request {
                    request_id: Uuid::new_v4(),
                    session_id,
                    runtime_id: Uuid::nil(),
                    command: Command::SaveTaskState {
                        projects: Vec::new(),
                        sessions: vec![stale],
                        live_session_ids: Vec::new(),
                        session_tails: Vec::new(),
                    },
                },
                EventSink::detached(),
                None,
            )
            .unwrap();
        let ResponsePayload::TaskStateSaved { sessions } = reply else {
            panic!("wrong save reply")
        };
        assert_eq!(sessions[0].history_generation, 1);
        assert!(sessions[0].turns.is_empty() && sessions[0].provider_cursor.is_none());
    }
    backend.task_store.write_batch(&old_batch).unwrap();
    let files = std::fs::read_to_string(repo.join("fixture.txt")).unwrap();
    drop(backend);
    let reloaded_store = StateStore::daemon(root.join("app.db"));
    let restored = reloaded_store.load().unwrap();
    let mut task = restored.sessions.into_iter().find(|s| s.id == session_id);
    if let Some(task) = task.as_mut() {
        reloaded_store.hydrate(task).unwrap();
    }
    drop(reloaded_store);
    let _ = std::fs::remove_dir_all(&root);

    let task = task.expect("a completed rewind must not turn the task into a discarded draft");
    assert_eq!(task.history_generation, 1);
    assert_eq!(task.title, "Keep this task");
    assert_eq!(task.provider, ProviderKind::Claude);
    assert_eq!(task.model.as_deref(), Some("claude-sonnet-4-6"));
    assert_eq!(task.reasoning_effort.as_deref(), Some("medium"));
    assert!(task.turns.is_empty() && task.provider_cursor.is_none());
    assert!(task.queued_messages.iter().any(|item| item.id == queued.id));
    assert!(task.messages.iter().any(|item| item.id == receipt.id));
    assert!(
        task.messages
            .iter()
            .any(|item| item.id == pending_receipt.id && item.content == "landed during rewind")
    );
    assert!(task.last_work_landed());
    assert_eq!(task.landed_at, Some(42));
    assert!(!task.provider_locked());
    assert!(!task.messages.is_empty());
    assert!(
        task.messages
            .iter()
            .all(|m| m.role == crate::model::MessageRole::System)
    );
    assert_eq!(files, "before the first message\n");
}

#[test]
fn an_imported_history_generation_must_fit_storage_before_the_task_is_added() {
    let root = std::env::temp_dir().join(format!("history-range-{}", Uuid::new_v4()));
    let (backend, _) = surface_test_backend(&root);
    let mut source = backend.task_state.lock().sessions[0].clone();
    backend.task_store.hydrate(&mut source).unwrap();
    source.id = Uuid::new_v4();
    source.history_generation = u64::MAX;
    let result = backend.handle(
        waku_protocol::Request {
            request_id: Uuid::new_v4(),
            session_id: source.id,
            runtime_id: Uuid::nil(),
            command: Command::SaveTaskState {
                projects: Vec::new(),
                sessions: vec![source.clone()],
                live_session_ids: Vec::new(),
                session_tails: Vec::new(),
            },
        },
        EventSink::detached(),
        None,
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("invalid task history generation")
    );
    assert!(
        !backend
            .task_state
            .lock()
            .sessions
            .iter()
            .any(|s| s.id == source.id)
    );
    drop(backend);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn checked_rewind_rejects_stale_history_before_touching_the_worktree() {
    let root = std::env::temp_dir().join(format!("rewind-stale-{}", Uuid::new_v4()));
    let (backend, id) = surface_test_backend(&root);
    let marker = root.join("repo").join("marker.txt");
    std::fs::write(&marker, "preserve").unwrap();
    let expected = {
        let mut state = backend.task_state.lock();
        let session = &mut state.sessions[0];
        backend.task_store.hydrate(session).unwrap();
        super::super::response_ops::RewindExpectation {
            turn_id: session.turns[0].id,
            tip_turn_id: session.turns.last().unwrap().id,
            history_generation: session.history_generation,
            metadata_revision: session.metadata_revision,
            provider: session.provider,
            cwd: root.join("repo"),
            message: session
                .messages
                .iter()
                .find(|message| message.role == crate::model::MessageRole::User)
                .unwrap()
                .clone(),
        }
    };
    let mut cases = Vec::new();
    let mut stale = expected.clone();
    stale.turn_id = Uuid::new_v4();
    cases.push(stale);
    let mut stale = expected.clone();
    stale.tip_turn_id = Uuid::new_v4();
    cases.push(stale);
    let mut stale = expected.clone();
    stale.history_generation += 1;
    cases.push(stale);
    let mut stale = expected.clone();
    stale.metadata_revision += 1;
    cases.push(stale);
    let mut stale = expected.clone();
    stale.provider = if expected.provider == ProviderKind::Codex {
        ProviderKind::Claude
    } else {
        ProviderKind::Codex
    };
    cases.push(stale);
    let mut stale = expected.clone();
    stale.cwd = root.join("other");
    cases.push(stale);
    let mut stale = expected.clone();
    stale.message.content.push_str(" changed");
    cases.push(stale);
    for expected in cases {
        let error = backend
            .rewind_session_to_message(
                id,
                1,
                Some(expected),
                Uuid::nil(),
                &crate::server::RuntimeCancellation::default(),
            )
            .unwrap_err();
        assert!(
            error.to_string().contains("task history or workspace changed"),
            "{error:#}"
        );
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "preserve");
    }
    drop(backend);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn rewind_reservation_fences_conflicting_catalog_saves_without_blocking_other_tasks() {
    use waku_protocol::task_metadata::{TaskMetadataEdit, TaskMetadataUpdate};
    let root = std::env::temp_dir().join(format!("rewind-save-fence-{}", Uuid::new_v4()));
    let (backend, id) = surface_test_backend(&root);
    let (project, task, parent_id, sibling_id, reservation) = {
        let mut state = backend.task_state.lock();
        backend.task_store.hydrate(&mut state.sessions[0]).unwrap();
        let project = state.projects[0].clone();
        let mut parent = AgentSession::new(project.id, ProviderKind::Codex);
        parent.begin_turn("parent task");
        parent.finish_active_turn(crate::model::TurnStatus::Completed);
        let parent_id = parent.id;
        state.sessions[0].side_chat_of = Some(parent_id);
        let task = state.sessions[0].clone();
        let mut sibling = AgentSession::new(project.id, ProviderKind::Codex);
        sibling.begin_turn("other task");
        sibling.finish_active_turn(crate::model::TurnStatus::Completed);
        let sibling_id = sibling.id;
        state.sessions.push(parent);
        state.sessions.push(sibling);
        state.mark_session_dirty(id);
        state.mark_session_dirty(parent_id);
        state.mark_session_dirty(sibling_id);
        backend.task_store.save(&mut state).unwrap();
        let reservation = backend.runtime_lifecycles.reserve_rewind(id).unwrap();
        (project, task, parent_id, sibling_id, reservation)
    };
    let request = |command| {
        backend.handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id: Uuid::nil(),
                runtime_id: Uuid::nil(),
                command,
            },
            EventSink::detached(),
            None,
        )
    };
    let rename = |session_id, title: &str| Command::UpdateTaskMetadata {
        updates: vec![TaskMetadataUpdate {
            session_id,
            edit: TaskMetadataEdit::Rename {
                title: title.into(),
            },
        }],
    };
    assert!(
        request(rename(id, "blocked"))
            .unwrap_err()
            .to_string()
            .contains("rewinding")
    );
    assert!(request(rename(sibling_id, "allowed")).is_ok());
    assert!(
        backend
            .remove_project(project.id)
            .unwrap_err()
            .to_string()
            .contains("rewinding")
    );
    assert!(
        backend
            .remove_session(parent_id)
            .unwrap_err()
            .to_string()
            .contains("rewinding")
    );
    assert!(!backend.removed_project_ids.lock().contains(&project.id));
    assert!(!backend.removed_session_ids.lock().contains(&id));
    let mut moved_project = project.clone();
    moved_project.path = root.join("elsewhere");
    assert!(
        request(Command::SaveTaskState {
            projects: vec![moved_project],
            live_session_ids: vec![],
            sessions: vec![],
            session_tails: vec![],
        })
        .unwrap_err()
        .to_string()
        .contains("rewinding")
    );
    let mut changed = task.clone();
    changed.title = "not saved".into();
    assert!(
        request(Command::SaveTaskState {
            projects: vec![],
            live_session_ids: vec![id],
            sessions: vec![changed],
            session_tails: vec![],
        })
        .unwrap_err()
        .to_string()
        .contains("rewinding")
    );
    {
        let state = backend.task_state.lock();
        assert_eq!(state.projects[0].path, project.path);
        assert_eq!(
            state
                .sessions
                .iter()
                .find(|task| task.id == id)
                .unwrap()
                .title,
            task.title
        );
        assert_eq!(
            state
                .sessions
                .iter()
                .find(|task| task.id == sibling_id)
                .unwrap()
                .title,
            "allowed"
        );
    }
    drop(reservation);
    assert!(request(rename(id, "after")).is_ok());
    assert!(backend.remove_session(parent_id).is_ok());
    drop(backend);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn exhausted_history_generation_fails_before_touching_files_or_a_provider() {
    let root = std::env::temp_dir().join(format!("history-exhausted-{}", Uuid::new_v4()));
    let (backend, id) = surface_test_backend(&root);
    {
        let mut state = backend.task_state.lock();
        backend.task_store.hydrate(&mut state.sessions[0]).unwrap();
        state.sessions[0].history_generation = i64::MAX as u64;
    }
    let result = backend.rewind_session_to_message(
        id,
        1,
        None,
        Uuid::nil(),
        &crate::server::RuntimeCancellation::default(),
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("history generation exhausted")
    );
    drop(backend);
    std::fs::remove_dir_all(root).unwrap();
}
