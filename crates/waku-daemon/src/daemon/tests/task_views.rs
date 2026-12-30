use super::*;

#[test]
fn landing_receipt_settles_in_place_and_stale_progress_cannot_restore_it() {
    use crate::model::{Message, TranscriptNotice};

    let mut existing = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    existing.push_message(MessageRole::Assistant, "provider output");
    let progress = Message::new(MessageRole::System, "Landing onto dev…");
    existing.messages.push(progress.clone());
    let stale = existing.clone();
    let mut completed = existing.clone();
    // A filtered client must neither erase nor overwrite provider output.
    completed.messages.remove(0);
    completed.messages[0].content = "Landed onto dev".into();
    completed.messages[0].notice = Some(TranscriptNotice::Landed {
        base: "dev".into(),
        commits: Vec::new(),
        ahead: 1,
    });

    preserve_task_view_projection(&existing, &mut completed);
    let restored: AgentSession =
        serde_json::from_str(&serde_json::to_string(&completed).unwrap()).unwrap();
    assert_eq!(restored.messages.len(), 2);
    assert_eq!(restored.messages[0].content, "provider output");
    assert_eq!(restored.messages[1].id, progress.id);
    assert_eq!(restored.messages[1].content, "Landed onto dev");
    assert!(matches!(
        &restored.messages[1].notice,
        Some(TranscriptNotice::Landed { base, ahead: 1, .. }) if base == "dev"
    ));

    let mut delayed = stale;
    preserve_task_view_projection(&restored, &mut delayed);
    assert_eq!(
        serde_json::to_value(&delayed.messages).unwrap(),
        serde_json::to_value(&restored.messages).unwrap()
    );
}

#[test]
fn landing_receipt_rpc_settles_in_place_and_fences_retired_history() {
    use crate::model::{Message, TranscriptNotice};

    let root = std::env::temp_dir().join(format!("waku-landing-receipt-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let request = |receipt: Message, settled, history_generation| {
        backend
            .handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id,
                    runtime_id: Uuid::nil(),
                    command: Command::SaveLandingReceipt {
                        history_generation,
                        receipt: Box::new(receipt),
                        settled,
                    },
                },
                EventSink::detached(),
                None,
            )
            .unwrap()
    };
    let stored = || {
        backend
            .task_store
            .load_session_detail(session_id)
            .unwrap()
            .unwrap()
    };
    let generation = stored().history_generation;
    let initial_messages = stored().messages.len();
    let progress = Message::new(MessageRole::System, "Requesting landing…");
    assert!(matches!(
        request(progress.clone(), false, generation),
        ResponsePayload::Ack
    ));

    let mut final_receipt = progress.clone();
    final_receipt.content = "Landed on dev".into();
    final_receipt.notice = Some(TranscriptNotice::Landed {
        base: "dev".into(),
        commits: Vec::new(),
        ahead: 1,
    });
    request(final_receipt, true, generation);
    request(progress.clone(), false, generation);
    request(progress.clone(), true, generation + 1);

    let detail = stored();
    assert_eq!(detail.messages.len(), initial_messages + 1);
    assert_eq!(detail.messages[initial_messages].id, progress.id);
    assert_eq!(detail.messages[initial_messages].content, "Landed on dev");
    assert!(matches!(
        &detail.messages[initial_messages].notice,
        Some(TranscriptNotice::Landed { .. })
    ));
    drop(backend);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn agent_land_finishes_a_resolved_merge_and_reconciles_a_manual_fast_forward() {
    use waku_protocol::git::{LandOutcome, PullStrategy};
    use waku_protocol::workspace::WorkspaceResult;

    for manual in [false, true] {
        let root = std::env::temp_dir().join(format!("waku-agent-land-{}", Uuid::new_v4()));
        let (backend, task) = surface_test_backend(&root);
        let repo = root.join("repo");
        let worktree = root.join("worktree");
        let git = |cwd: &Path, args: &[&str]| {
            let output = std::process::Command::new("git")
                .current_dir(cwd)
                .args([
                    "-c",
                    "user.name=Landing Test",
                    "-c",
                    "user.email=land@example.test",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        let commit = |cwd: &Path, text: &str| {
            std::fs::write(cwd.join("conflict.txt"), text).unwrap();
            git(cwd, &["add", "conflict.txt"]);
            git(cwd, &["commit", "-m", text]);
        };
        git(&repo, &["init", "-b", "main"]);
        commit(&repo, "original");
        git(
            &repo,
            &["worktree", "add", "--detach", worktree.to_str().unwrap()],
        );
        commit(&worktree, "task change");
        commit(&repo, "base change");
        {
            let mut state = backend.task_state.lock();
            state.session_mut(task).unwrap().workspace = SessionWorkspace::Worktree {
                path: worktree.clone(),
                name: "worktree".into(),
                branch: None,
                base_branch: Some("main".into()),
                adopted_by: None,
                borrowed: false,
            };
        }

        let land = |agent| {
            backend.handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id: Uuid::nil(),
                    runtime_id: Uuid::nil(),
                    command: Command::AgentLand {
                        strategy: PullStrategy::Merge,
                    },
                },
                EventSink::detached(),
                agent,
            )
        };
        assert!(land(None).is_err());
        assert!(matches!(
            land(Some(task)).unwrap(),
            ResponsePayload::Workspace {
                result: WorkspaceResult::Land {
                    outcome: LandOutcome::Conflict { .. }
                }
            }
        ));
        assert!(backend.task_store.load().unwrap().sessions[0].last_work_hit_land_conflict());

        commit(&worktree, "resolved");
        if manual {
            let head = std::process::Command::new("git")
                .current_dir(&worktree)
                .args(["rev-parse", "HEAD"])
                .output()
                .unwrap();
            git(
                &repo,
                &[
                    "merge",
                    "--ff-only",
                    std::str::from_utf8(&head.stdout).unwrap().trim(),
                ],
            );
        }
        let ResponsePayload::Workspace {
            result: WorkspaceResult::Land { outcome },
        } = land(Some(task)).unwrap()
        else {
            panic!("expected a landing outcome");
        };
        assert_eq!(matches!(outcome, LandOutcome::AlreadyLanded { .. }), manual);
        assert!(matches!(
            outcome,
            LandOutcome::Landed { .. } | LandOutcome::AlreadyLanded { .. }
        ));
        let stored = backend.task_store.load().unwrap();
        assert!(stored.sessions[0].last_work_landed());
        assert!(!stored.sessions[0].last_work_hit_land_conflict());
        assert_eq!(
            std::fs::read_to_string(repo.join("conflict.txt")).unwrap(),
            "resolved"
        );
        drop(backend);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn landing_activity_releases_task_state_while_waiting_for_sqlite() {
    let root = std::env::temp_dir().join(format!("waku-landing-writer-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let mut sqlite = rusqlite::Connection::open(backend.task_store.path()).unwrap();
    let blocker = sqlite
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let outcome = waku_protocol::git::LandOutcome::Landed {
        base: "dev".into(),
        commits: Vec::new(),
        ahead: 1,
    };

    let (released, recorded) = std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            catalog_ops::record_land_outcome(
                &backend.task_state,
                &backend.task_store,
                Some(session_id),
                &root.join("repo"),
                &outcome,
            )
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut released = false;
        while std::time::Instant::now() < deadline {
            if backend.task_state.try_lock().is_some_and(|state| {
                state
                    .sessions
                    .iter()
                    .any(|session| session.id == session_id && session.last_work_landed())
            }) {
                released = !worker.is_finished();
                break;
            }
            std::thread::yield_now();
        }
        blocker.rollback().unwrap();
        (released, worker.join().unwrap())
    });
    assert!(
        released,
        "the catalog is readable while the marker waits for its writer"
    );
    assert!(recorded);
    assert!(backend.task_store.load().unwrap().sessions[0].last_work_landed());
    drop(sqlite);
    drop(backend);
    std::fs::remove_dir_all(root).unwrap();
}

fn next(events: &crossbeam_channel::Receiver<waku_protocol::ServerMessage>) -> DriverEvent {
    loop {
        if let waku_protocol::ServerMessage::Event(event) = events
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
        {
            return event_from_wire(event.event).unwrap();
        }
    }
}

#[test]
fn task_views_hydrate_off_the_state_lock_and_publish_before_waiting_deltas() {
    use waku_protocol::task_metadata::{TaskMetadataEdit, TaskMetadataUpdate};
    use waku_protocol::transcript::TaskViewPayloadInterest;

    for warm_during_read in [false, true] {
        let root = std::env::temp_dir().join(format!("task-view-hydration-{}", Uuid::new_v4()));
        let (backend, session_id) = surface_test_backend(&root);
        let runtime_id = Uuid::new_v4();
        let sink = EventSink::detached().begin_session_runtime(session_id, runtime_id);
        let (client, events) = sink.tapped_connection();
        let (sender, receiver) = driver::test_event_channel();
        let forwarder = backend
            .register_runtime_forwarder(
                session_id,
                runtime_generation_entry(runtime_id, Arc::new(CaptureDriver::default()), &root),
                receiver,
                sink,
            )
            .unwrap();
        let call = |command| {
            backend
                .handle(
                    Request {
                        request_id: Uuid::new_v4(),
                        session_id,
                        runtime_id,
                        command,
                    },
                    client.clone(),
                    None,
                )
                .unwrap()
        };
        let view = |generation, payloads| {
            call(Command::SetTaskView {
                detail: true,
                generation,
                payloads,
            })
        };
        backend.task_state.lock().sessions[0].release_transcript();
        view(1, TaskViewPayloadInterest::Compact);
        let DriverEvent::TaskViewSnapshot { session, .. } = next(&events) else {
            panic!("expected a compact snapshot");
        };
        assert!(session.turns.is_empty());
        assert!(!backend.task_state.lock().sessions[0].detail_loaded);

        let timeout = std::time::Duration::from_secs(5);
        let (detail_read, read_ready) = crossbeam_channel::bounded(1);
        let (resume, resume_read) = crossbeam_channel::bounded(1);
        *backend.runtime_lifecycles.task_view_detail_read.lock() = Some(Arc::new(move || {
            detail_read.send(()).unwrap();
            resume_read.recv_timeout(timeout).unwrap();
        }));
        let (event_received, event_waiting) = crossbeam_channel::bounded(1);
        *backend.runtime_lifecycles.event_received.lock() = Some(Arc::new(move |_, _| {
            event_received.try_send(()).ok();
        }));

        std::thread::scope(|scope| {
            let request = scope.spawn(|| view(2, TaskViewPayloadInterest::All));
            read_ready.recv_timeout(timeout).unwrap();
            let lifecycle = backend.runtime_lifecycles.session(session_id);
            assert!(lifecycle.try_lock().is_none());
            assert!(matches!(
                call(Command::UpdateTaskMetadata {
                    updates: vec![TaskMetadataUpdate {
                        session_id,
                        edit: TaskMetadataEdit::Rename {
                            title: "Renamed during hydration".into(),
                        },
                    }],
                }),
                ResponsePayload::TaskStateSaved { .. }
            ));
            if warm_during_read {
                call(Command::HydrateSession { session_id });
                let mut state = backend.task_state.lock();
                let session = state.session_mut(session_id).unwrap();
                assert!(session.detail_loaded);
                session
                    .queued_messages
                    .push(crate::model::QueuedMessage::new("resident edit"));
                session.status = crate::model::SessionStatus::Working;
            }
            sender.send(DriverEvent::TurnStarted).unwrap();
            event_waiting.recv_timeout(timeout).unwrap();
            sender
                .send(DriverEvent::TextDelta("after snapshot".into()))
                .unwrap();
            assert!(events.try_recv().is_err());

            resume.send(()).unwrap();
            assert!(matches!(request.join().unwrap(), ResponsePayload::Ack));
            let DriverEvent::TaskViewSnapshot {
                session, settle, ..
            } = next(&events)
            else {
                panic!("the full snapshot must precede the waiting event");
            };
            assert_eq!(session.title, "Renamed during hydration");
            assert_eq!(session.metadata_revision, 1);
            assert_eq!(session.turns.len(), 1);
            assert_eq!(settle, !warm_during_read);
            assert_eq!(session.queued_messages.len(), usize::from(warm_during_read));
            assert!(matches!(next(&events), DriverEvent::TurnStarted));
            assert!(
                matches!(next(&events), DriverEvent::TextDelta(text) if text == "after snapshot")
            );
        });
        drop(sender);
        forwarder.join().unwrap();
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn task_views_handoff_recovers_hidden_output_and_fences_stale_saves() {
    let root = std::env::temp_dir().join(format!("task-view-handoff-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let runtime_id = Uuid::new_v4();
    let sink = EventSink::detached().begin_session_runtime(session_id, runtime_id);
    let (client, events) = sink.tapped_connection();
    let (sender, receiver) = driver::test_event_channel();
    let driver = Arc::new(CaptureDriver::default());
    let forwarder = backend
        .register_runtime_forwarder(
            session_id,
            runtime_generation_entry(runtime_id, driver.clone(), &root),
            receiver,
            sink,
        )
        .unwrap();
    let view = |detail, generation| {
        backend
            .handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id,
                    runtime_id,
                    command: Command::SetTaskView {
                        detail,
                        generation,
                        payloads: Default::default(),
                    },
                },
                client.clone(),
                None,
            )
            .unwrap()
    };
    view(false, 1);
    assert!(matches!(
        next(&events),
        DriverEvent::TaskViewSnapshot { detail: false, .. }
    ));
    let turn_id = Uuid::new_v4();
    backend
        .handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id,
                runtime_id,
                command: Command::Prompt {
                    runtime_mode: None,
                    prompt: "go".into(),
                    turn_id: Some(turn_id),
                    message_id: Some(Uuid::new_v4()),
                    hidden: false,
                    attachments: Vec::new(),
                },
            },
            client.clone(),
            None,
        )
        .unwrap();
    sender.send(DriverEvent::TurnStarted).unwrap();
    sender
        .send(DriverEvent::TextDelta("unseen answer".into()))
        .unwrap();
    sender
        .send(DriverEvent::Permission {
            request_id: "permission-1".into(),
            title: "Allow?".into(),
            title_i18n: None,
            detail: String::new(),
            detail_i18n: None,
            options: Vec::new(),
        })
        .unwrap();
    assert!(matches!(next(&events), DriverEvent::PromptSubmitted { .. }));
    assert!(matches!(next(&events), DriverEvent::TurnStarted));
    assert!(matches!(next(&events), DriverEvent::Permission { .. }));
    assert!(events.try_recv().is_err());
    view(true, 3);
    let DriverEvent::TaskViewSnapshot {
        session,
        detail: true,
        ..
    } = next(&events)
    else {
        panic!("snapshot must precede live output")
    };
    assert!(
        session
            .messages
            .iter()
            .any(|message| message.content == "unseen answer")
    );
    assert_eq!(session.active_turn_id(), Some(turn_id));
    assert!(
        matches!(next(&events), DriverEvent::Permission { request_id, .. } if request_id == "permission-1")
    );
    sender
        .send(DriverEvent::RequestSettled {
            request_id: "permission-1".into(),
        })
        .unwrap();
    assert!(matches!(next(&events), DriverEvent::RequestSettled { .. }));
    view(false, 2); // Delayed navigation cannot cancel the newer observation.
    sender
        .send(DriverEvent::TextDelta(" continues".into()))
        .unwrap();
    assert!(matches!(next(&events), DriverEvent::TextDelta(text) if text == " continues"));

    let mut queued = crate::model::QueuedMessage::new("also this");
    queued.display_content = Some("steer presentation".into());
    {
        let mut state = backend.task_state.lock();
        let task = state.session_mut(session_id).unwrap();
        task.queued_messages.push(queued.clone());
        let mut preview = crate::model::Message::new(MessageRole::User, queued.content.clone());
        preview.id = queued.id;
        task.messages.push(preview);
        backend.task_store.save(&mut state).unwrap();
    }
    let steer = || {
        backend
            .handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id,
                    runtime_id,
                    command: Command::Steer {
                        prompt: queued.content.clone(),
                        hidden: false,
                        queued_message: Some(queued.clone()),
                    },
                },
                client.clone(),
                None,
            )
            .unwrap()
    };
    let before = driver.steers.lock().len();
    steer();
    steer();
    assert_eq!(driver.steers.lock().len(), before + 1);
    sender
        .send(DriverEvent::SteerAccepted {
            submission_id: None,
            message: queued.content.clone(),
            sent_by_task: None,
            hidden: false,
            report_trigger: None,
        })
        .unwrap();
    assert!(matches!(next(&events), DriverEvent::SteerAccepted { .. }));
    steer();
    assert_eq!(driver.steers.lock().len(), before + 1);
    {
        let state = backend.task_state.lock();
        let task = state
            .sessions
            .iter()
            .find(|task| task.id == session_id)
            .unwrap();
        let accepted = task
            .messages
            .iter()
            .find(|message| message.id == queued.id)
            .unwrap();
        assert_eq!(
            accepted.display_content.as_deref(),
            Some("steer presentation")
        );
        assert!(
            !task
                .queued_messages
                .iter()
                .any(|message| message.id == queued.id)
        );
    }

    let mut stale = *session;
    stale.messages.clear();
    backend
        .handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id,
                runtime_id,
                command: Command::SaveTaskState {
                    projects: Vec::new(),
                    live_session_ids: vec![session_id],
                    sessions: vec![stale],
                    session_tails: Vec::new(),
                },
            },
            client.clone(),
            None,
        )
        .unwrap();
    view(true, 4);
    let DriverEvent::TaskViewSnapshot { session, .. } = next(&events) else {
        panic!("missing refreshed snapshot")
    };
    assert!(
        session
            .messages
            .iter()
            .any(|message| message.content == "unseen answer continues")
    );
    view(false, 5);
    assert!(matches!(
        next(&events),
        DriverEvent::TaskViewSnapshot { detail: false, .. }
    ));
    sender
        .send(DriverEvent::TurnFinished {
            success: true,
            summary: None,
            summary_i18n: None,
        })
        .unwrap();
    assert!(matches!(
        next(&events),
        DriverEvent::TurnFinished { success: true, .. }
    ));
    drop(sender);
    forwarder.join().unwrap();
    assert!(
        backend.sessions.lock().contains_key(&session_id),
        "unobserve must not close the provider"
    );
    let removed = backend.remove_runtime(session_id, Some(runtime_id), false);
    drop(removed);
    let mut stale = backend
        .task_state
        .lock()
        .sessions
        .iter()
        .find(|session| session.id == session_id)
        .unwrap()
        .clone();
    stale.messages.clear();
    let save = |session| {
        backend
            .handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id,
                    runtime_id,
                    command: Command::SaveTaskState {
                        projects: Vec::new(),
                        live_session_ids: vec![session_id],
                        sessions: vec![session],
                        session_tails: Vec::new(),
                    },
                },
                client.clone(),
                None,
            )
            .unwrap()
    };
    save(stale);
    let mut prepared = backend
        .task_state
        .lock()
        .sessions
        .iter()
        .find(|session| session.id == session_id)
        .unwrap()
        .clone();
    assert!(
        prepared
            .messages
            .iter()
            .any(|message| message.content == "unseen answer continues"),
        "a final save after process exit cannot erase hidden output"
    );
    let new_turn = prepared.begin_turn_with_presentation(
        "next prompt",
        Some("composer presentation".into()),
        Vec::new(),
        Vec::new(),
    );
    save(prepared.clone());
    prepared.finish_active_turn(TurnStatus::Failed);
    prepared.status = SessionStatus::Failed;
    save(prepared);
    let state = backend.task_state.lock();
    let session = state
        .sessions
        .iter()
        .find(|session| session.id == session_id)
        .unwrap();
    assert_eq!(session.turns.last().unwrap().id, new_turn);
    assert_eq!(session.turns.last().unwrap().status, TurnStatus::Failed);
    assert!(
        session
            .messages
            .iter()
            .any(|message| message.display_content.as_deref() == Some("composer presentation"))
    );
    drop(state);
    drop(backend);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn delayed_startup_save_cannot_recreate_an_assigned_worktree() {
    let root = std::env::temp_dir().join(format!("task-view-workspace-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let (sink, _events) = EventSink::detached().tapped_connection();
    sink.set_task_view(false, 1, Default::default());
    assert!(sink.task_views_enabled());
    let mut draft = backend
        .task_store
        .load_session_detail(session_id)
        .unwrap()
        .unwrap();
    draft.workspace = SessionWorkspace::NewWorktree {
        base_branch: Some("dev".into()),
    };
    let save = |session| {
        backend
            .handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id,
                    runtime_id: Uuid::nil(),
                    command: Command::SaveTaskState {
                        projects: Vec::new(),
                        live_session_ids: vec![session_id],
                        sessions: vec![session],
                        session_tails: Vec::new(),
                    },
                },
                sink.clone(),
                None,
            )
            .unwrap()
    };
    save(draft.clone());
    let mut assigned = draft.clone();
    assigned.workspace = SessionWorkspace::Worktree {
        path: root.join("assigned"),
        name: "assigned".into(),
        branch: None,
        base_branch: Some("dev".into()),
        adopted_by: None,
        borrowed: false,
    };
    save(assigned.clone());
    // A UI save captured while preparation was running arrives after registration.
    // Equal timestamps are realistic: submission and registration share a second.
    save(draft);
    let stored = backend
        .task_store
        .load_session_detail(session_id)
        .unwrap()
        .unwrap();
    assert_eq!(stored.workspace, assigned.workspace);
    drop(backend);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn workspace_recovery_reuses_runtime_and_restores_only_after_explicit_choice() {
    let root = std::env::temp_dir().join(format!("workspace-recovery-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let repo = root.join("repo");
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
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
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.com",
        "commit",
        "--allow-empty",
        "-m",
        "seed",
        "--quiet",
    ]);
    let original = root.join("original");
    git(&["worktree", "add", "--detach", original.to_str().unwrap()]);
    let draft = SessionWorkspace::NewWorktree { base_branch: None };
    backend.task_state.lock().sessions[0].workspace = draft.clone();
    let runtime_id = Uuid::new_v4();
    backend.sessions.lock().insert(
        session_id,
        runtime_generation_entry(runtime_id, Arc::new(CaptureDriver::default()), &original),
    );
    let recovered = backend
        .recover_task_workspace(session_id, None, false)
        .unwrap()
        .unwrap();
    assert_eq!(recovered.path(), Some(original.as_path()));
    assert_eq!(
        backend
            .task_store
            .load_session_detail(session_id)
            .unwrap()
            .unwrap()
            .workspace,
        recovered
    );
    backend.sessions.lock().remove(&session_id);
    backend.task_state.lock().sessions[0].workspace = draft.clone();
    // No assignment or snapshot: an ordinary follow-up never creates a checkout.
    let before = crate::repo::list_worktrees(&repo, false).unwrap().unwrap();
    assert!(
        backend
            .recover_task_workspace(session_id, None, false)
            .unwrap()
            .is_none()
    );
    assert!(
        backend
            .recover_task_workspace(session_id, None, true)
            .is_err()
    );
    assert_eq!(
        crate::repo::list_worktrees(&repo, false)
            .unwrap()
            .unwrap()
            .len(),
        before.len()
    );
    assert!(
        backend
            .recover_task_workspace(session_id, Some(root.clone()), false)
            .is_err()
    );
    assert_eq!(backend.task_state.lock().sessions[0].workspace, draft);
    // Selecting an existing checkout recovers its uncommitted files unchanged.
    std::fs::write(original.join("unsaved.txt"), "keep me").unwrap();
    let selected = backend
        .recover_task_workspace(session_id, Some(original.clone()), false)
        .unwrap()
        .unwrap();
    assert_eq!(
        selected.path(),
        Some(dunce::canonicalize(&original).unwrap().as_path())
    );
    assert_eq!(
        std::fs::read_to_string(original.join("unsaved.txt")).unwrap(),
        "keep me"
    );
    backend.task_state.lock().sessions[0].workspace = draft;
    std::fs::write(repo.join("saved.txt"), "checkpoint contents").unwrap();
    crate::checkpoint::capture_turn(&repo, session_id, 1).unwrap();
    // A legacy snapshot without a recorded base must not detach the task onto
    // unrelated synthetic history. The existing-checkout action remains usable.
    assert!(
        backend
            .recover_task_workspace(session_id, None, true)
            .is_err()
    );
    crate::checkpoint::capture_turn_start(&repo, session_id, 2).unwrap();
    crate::checkpoint::capture_turn(&repo, session_id, 2).unwrap();
    let restored = backend
        .recover_task_workspace(session_id, None, true)
        .unwrap()
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(restored.path().unwrap().join("saved.txt")).unwrap(),
        "checkpoint contents"
    );
    assert!(!restored.is_borrowed());
    let head = |cwd: &Path| {
        std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(cwd)
            .output()
            .unwrap()
            .stdout
    };
    assert_eq!(
        head(restored.path().unwrap()),
        head(&repo),
        "restoration retains the real commit history"
    );
    assert_eq!(
        backend
            .recover_task_workspace(session_id, None, true)
            .unwrap(),
        Some(restored.clone())
    );
    // Remove only the checkout created by this explicit repair; the fixture owns both.
    crate::worktree::remove(restored.path().unwrap(), true).unwrap();
    drop(backend);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn submission_check_returns_only_the_header_or_a_bounded_replacement_page() {
    let root = std::env::temp_dir().join(format!("submission-check-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let (project_id, provider, last_turn_id) = {
        let mut state = backend.task_state.lock();
        let session = state.session_mut(session_id).unwrap();
        backend.task_store.hydrate(session).unwrap();
        // A historical prompt must never ride along with the current send.
        session.messages[0].content = "historical".repeat(100_000);
        let turn = session.begin_turn("latest");
        session.mark_active_turn_provider_started();
        session.status = SessionStatus::Idle;
        let result = (session.project_id, session.provider, turn);
        backend.task_store.save(&mut state).unwrap();
        result
    };
    let check = |project_id, runtime_id, last_turn_id| {
        backend.handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id,
                runtime_id,
                command: Command::CheckSubmission {
                    project_id,
                    provider,
                    history_generation: 0,
                    last_turn_id,
                    last_turn_count: 2,
                    interrupted: true,
                },
            },
            EventSink::detached(),
            None,
        )
    };
    assert!(check(Uuid::new_v4(), Uuid::nil(), Some(last_turn_id)).is_err());
    for (owner, tail, fresh) in [
        (Uuid::nil(), Some(last_turn_id), true),
        (Uuid::nil(), None, false),
        (Uuid::new_v4(), Some(last_turn_id), false),
    ] {
        let reply = check(project_id, owner, tail).unwrap();
        assert!(serde_json::to_vec(&reply).unwrap().len() < 16 * 1024);
        let ResponsePayload::SubmissionState {
            runtime_id,
            header,
            refresh,
        } = reply
        else {
            panic!("unexpected submission response");
        };
        assert!(runtime_id.is_none());
        assert!(
            header.messages.is_empty()
                && header.turns.is_empty()
                && header.transcript_blocks.is_empty()
        );
        assert_eq!(refresh.is_none(), fresh);
        if let Some(page) = refresh {
            assert!(page.has_more_before && !page.has_more_after);
            assert_eq!(page.entries.len(), 1);
            assert!(page.navigation.is_none());
            assert_eq!(page.turns[0].id, last_turn_id);
        }
    }

    // The indexed tail has settled but the saved status still says working.
    {
        let mut state = backend.task_state.lock();
        let session = state.session_mut(session_id).unwrap();
        session.finish_active_turn(TurnStatus::Completed);
        session.status = SessionStatus::Working;
        state.mark_session_dirty(session_id);
        backend.task_store.save(&mut state).unwrap();
    }
    assert!(check(project_id, Uuid::nil(), Some(last_turn_id)).is_err());
    {
        let mut state = backend.task_state.lock();
        let live = state.sessions.iter_mut().find(|s| s.id == session_id).unwrap();
        live.status = SessionStatus::Idle;
    }
    assert!(matches!(
        check(project_id, Uuid::nil(), Some(last_turn_id)).unwrap(),
        ResponsePayload::SubmissionState { header, refresh: None, .. }
            if header.status == SessionStatus::Idle
    ));
    {
        let mut state = backend.task_state.lock();
        let live = state.sessions.iter_mut().find(|s| s.id == session_id).unwrap();
        live.begin_turn("another client");
    }
    assert!(check(project_id, Uuid::nil(), Some(last_turn_id)).is_err());
}

#[test]
fn submission_check_interrupts_an_orphaned_preparation_only_when_idle() {
    let root = std::env::temp_dir().join(format!("orphan-check-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let (project_id, provider, turn_id) = {
        let mut state = backend.task_state.lock();
        let session = state.session_mut(session_id).unwrap();
        backend.task_store.hydrate(session).unwrap();
        let turn_id = session.begin_turn("pending");
        session.status = SessionStatus::Connecting;
        let result = (session.project_id, session.provider, turn_id);
        backend.task_store.save(&mut state).unwrap();
        result
    };
    let check = || {
        backend.handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id,
                runtime_id: Uuid::nil(),
                command: Command::CheckSubmission {
                    project_id,
                    provider,
                    history_generation: 0,
                    last_turn_id: Some(turn_id),
                    last_turn_count: 2,
                    interrupted: false,
                },
            },
            EventSink::detached(),
            None,
        )
    };
    assert!(check().is_err());
    {
        let mut state = backend.task_state.lock();
        state.session_mut(session_id).unwrap().status = SessionStatus::Idle;
        backend.task_store.save(&mut state).unwrap();
    }
    let ResponsePayload::SubmissionState {
        refresh: Some(page),
        ..
    } = check().unwrap()
    else {
        panic!("expected a corrected transcript");
    };
    let tail = page.turns.last().unwrap();
    assert_eq!(tail.id, turn_id);
    assert_eq!(tail.status, TurnStatus::Interrupted);
    assert!(matches!(
        check().unwrap(),
        ResponsePayload::SubmissionState { refresh: None, .. }
    ));
}
