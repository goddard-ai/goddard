#[cfg(unix)]
mod codex_history;

mod cancellation;
#[cfg(unix)]
mod rewind_persistence;
#[cfg(unix)]
mod rewind_safety;

use super::*;
use crate::model::{ActivityItem, MessageRole, TranscriptBlock};
use waku_protocol::boss::{BossOperation, BossResult};
use waku_protocol::chains::{
    ChainControl, ChainDefinition, ChainOperation, ChainResult, ChainStatus, ChainStepDefinition,
    HandoffBoundary, ResultDisposition, StepStatus,
};

fn detailed_session() -> AgentSession {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.begin_turn("Ask");
    session.push_message(MessageRole::Assistant, "an answer");
    session
}

#[test]
fn checked_response_fork_rejects_stale_history_before_provider_work() {
    let root = std::env::temp_dir().join(format!("checked-fork-{}", Uuid::new_v4()));
    let (backend, id) = surface_test_backend(&root);
    let expected = {
        let mut state = backend.task_state.lock();
        let session = &mut state.sessions[0];
        backend.task_store.hydrate(session).unwrap();
        session.provider = ProviderKind::Codex;
        session.provider_cursor = Some(crate::model::ProviderResumeCursor::Codex {
            thread_id: "no-provider-should-run".into(),
        });
        session.turns[0].provider_turn_started = true;
        let expected = super::response_ops::ForkExpectation {
            turn_id: session.turns[0].id,
            tip_turn_id: session.turns[0].id,
            history_generation: session.history_generation,
            metadata_revision: session.metadata_revision,
            provider: session.provider,
            provider_cursor: session.provider_cursor.clone().unwrap(),
            project_id: session.project_id,
            workspace: session.workspace.clone(),
            cwd: root.join("repo"),
            operation_id: None,
        };
        state.mark_session_dirty(id);
        backend.task_store.save(&mut state).unwrap();
        expected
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
    stale.project_id = Uuid::new_v4();
    cases.push(stale);
    let mut stale = expected.clone();
    stale.provider_cursor = crate::model::ProviderResumeCursor::Codex {
        thread_id: "changed".into(),
    };
    cases.push(stale);
    let mut stale = expected.clone();
    stale.workspace = crate::model::SessionWorkspace::NewWorktree { base_branch: None };
    cases.push(stale);
    let mut stale = expected.clone();
    stale.cwd = root.join("other");
    cases.push(stale);
    let mut stale = expected;
    stale.provider = ProviderKind::Claude;
    cases.push(stale);
    for stale in cases {
        let error = backend
            .fork_session_from_response(id, 1, Some(stale))
            .unwrap_err();
        assert!(
            error.to_string().contains("history or workspace changed"),
            "{error:#}"
        );
        assert_eq!(backend.task_state.lock().sessions.len(), 1);
    }
    drop(backend);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn corrupt_boss_history_does_not_prevent_daemon_startup_or_overwrite_the_store() {
    for missing in [false, true] {
        let root = std::env::temp_dir().join(format!("boss-startup-{}", Uuid::new_v4()));
        let boss_root = root.join("boss");
        drop(crate::boss::BossService::open(boss_root.clone()).unwrap());
        let manifest = boss_root.join("boss.json");
        let original = std::fs::read(&manifest).unwrap();
        let mut corrupt: serde_json::Value = serde_json::from_slice(&original).unwrap();
        corrupt["retiredHistory"] = serde_json::json!({"slot": 0, "digest": "mismatch"});
        let corrupt = serde_json::to_vec(&corrupt).unwrap();
        std::fs::write(&manifest, &corrupt).unwrap();
        let history = boss_root.join("retired-employees-0.json");
        if !missing {
            std::fs::write(&history, "invalid json").unwrap();
        }
        let settings = DaemonSettingsStore::open(root.join("settings.json")).unwrap();
        let mut document = settings.get();
        document.boss_experiment_enabled = true;
        settings.replace(document).unwrap();

        let (backend, session_id) = surface_test_backend(&root);
        assert!(
            backend
                .task_state
                .lock()
                .sessions
                .iter()
                .any(|session| session.id == session_id)
        );
        assert!(backend.settings.get().boss_experiment_enabled);
        assert!(!backend.boss.is_active());
        let error = backend
            .handle_boss_operation(
                None,
                BossOperation::Open {
                    provider: ProviderKind::Codex,
                    model: None,
                    mode: Default::default(),
                },
                &EventSink::detached(),
            )
            .unwrap_err();
        assert!(format!("{error:#}").contains(if missing {
            "reading Boss employee history"
        } else {
            "invalid Boss employee history"
        }));
        assert!(!backend.boss.is_active());
        assert_eq!(std::fs::read(&manifest).unwrap(), corrupt);
        if !missing {
            assert_eq!(std::fs::read(&history).unwrap(), b"invalid json");
        }

        // Repairing the store allows activation without restarting the daemon.
        std::fs::write(&manifest, original).unwrap();
        backend.boss.activate().unwrap();
        assert!(backend.boss.is_active());
        drop(backend);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn employee_archive_guard_preserves_dirty_and_unlanded_work() {
    let root = std::env::temp_dir().join(format!("archive-guard-{}", Uuid::new_v4()));
    let repository = root.join("repository");
    let worktree = root.join("worktree");
    std::fs::create_dir_all(&repository).unwrap();
    let git = |cwd: &Path, args: &[&str]| {
        let output = crate::command_env::search_path_command("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&repository, &["init", "--quiet", "-b", "main"]);
    git(&repository, &["config", "user.name", "Goddard Tests"]);
    git(&repository, &["config", "user.email", "waku@example.com"]);
    std::fs::write(repository.join("README.md"), "base\n").unwrap();
    git(&repository, &["add", "."]);
    git(&repository, &["commit", "--quiet", "-m", "initial"]);
    git(
        &repository,
        &[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            worktree.to_str().unwrap(),
        ],
    );

    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.boss_managed = true;
    session.workspace = SessionWorkspace::Worktree {
        path: worktree.clone(),
        name: "employee".into(),
        branch: None,
        base_branch: Some("main".into()),
        adopted_by: None,
        borrowed: false,
    };
    assert_eq!(
        WakuBackend::employee_archive_blocker(&session).unwrap(),
        None
    );

    std::fs::write(worktree.join("scratch.txt"), "unfinished\n").unwrap();
    assert!(matches!(
        WakuBackend::employee_archive_blocker(&session).unwrap(),
        Some((path, "uncommitted work")) if path == worktree
    ));
    std::fs::remove_file(worktree.join("scratch.txt")).unwrap();

    std::fs::write(worktree.join("land-me.txt"), "commit\n").unwrap();
    git(&worktree, &["add", "."]);
    git(&worktree, &["commit", "--quiet", "-m", "employee work"]);
    assert!(matches!(
        WakuBackend::employee_archive_blocker(&session).unwrap(),
        Some((path, "unlanded commits")) if path == worktree
    ));
    std::fs::remove_dir_all(&worktree).unwrap();
    assert_eq!(
        WakuBackend::employee_archive_blocker(&session).unwrap(),
        None
    );
    std::fs::remove_dir_all(root).ok();
}

/// The wire session a client sends after `baseline`: full scalars, but
/// `messages`/`transcript_blocks` carry only the appended tail.
fn tail_wire(base: &AgentSession, full: &AgentSession) -> (AgentSession, SessionDetailTail) {
    let mut wire = full.clone();
    wire.messages = wire.messages.split_off(base.messages.len());
    wire.transcript_blocks = wire
        .transcript_blocks
        .split_off(base.transcript_blocks.len());
    let tail = SessionDetailTail {
        session_id: base.id,
        messages_from: base.messages.len() as u32,
        transcript_blocks_from: base.transcript_blocks.len() as u32,
        prefix_signature: detail_prefix_signature(&base.messages, &base.transcript_blocks),
    };
    (wire, tail)
}

#[test]
fn tail_save_splices_onto_the_resident_prefix() {
    let baseline = detailed_session();
    let mut full = baseline.clone();
    full.push_message(MessageRole::Assistant, "a follow-up");
    let (mut wire, tail) = tail_wire(&baseline, &full);

    let mut bases = HashMap::new();
    splice_session_tail(&[baseline], &mut bases, &mut wire, tail);

    assert_eq!(wire.messages.len(), full.messages.len());
    assert_eq!(
        wire.messages.last().unwrap().content,
        full.messages.last().unwrap().content
    );
    assert_eq!(
        wire.messages[..2]
            .iter()
            .map(|m| m.content.clone())
            .collect::<Vec<_>>(),
        vec!["Ask".to_owned(), "an answer".to_owned()]
    );
}

#[test]
fn tail_save_with_a_diverged_resident_prefix_merges_as_a_skeleton() {
    let baseline = detailed_session();
    let mut resident = baseline.clone();
    // Another writer landed first — the resident prefix no longer
    // matches the client's claimed one.
    resident.messages[1].content = "someone else's answer".to_owned();
    let mut full = baseline.clone();
    full.push_message(MessageRole::Assistant, "a follow-up");
    let (mut wire, tail) = tail_wire(&baseline, &full);

    let mut bases = HashMap::new();
    splice_session_tail(&[resident], &mut bases, &mut wire, tail);

    assert!(!wire.detail_loaded);
    assert!(wire.messages.is_empty());
    assert!(wire.transcript_blocks.is_empty());
}

#[test]
fn tail_save_splices_onto_a_stored_row_when_nothing_is_resident() {
    let baseline = detailed_session();
    let mut full = baseline.clone();
    full.push_message(MessageRole::Assistant, "a follow-up");
    let (mut wire, tail) = tail_wire(&baseline, &full);

    let mut bases = HashMap::from([(baseline.id, baseline)]);
    splice_session_tail(&[], &mut bases, &mut wire, tail);

    assert_eq!(wire.messages.len(), full.messages.len());
    assert_eq!(wire.messages.last().unwrap().content, "a follow-up");
}

#[test]
fn tail_save_without_any_prefix_merges_as_a_skeleton() {
    let baseline = detailed_session();
    let mut full = baseline.clone();
    full.push_message(MessageRole::Assistant, "a follow-up");
    let (mut wire, tail) = tail_wire(&baseline, &full);

    // Neither resident nor stored — the tail has nothing to land on.
    let mut bases = HashMap::new();
    splice_session_tail(&[], &mut bases, &mut wire, tail);

    assert!(!wire.detail_loaded);
    assert!(wire.messages.is_empty());
}

#[test]
fn a_zero_prefix_tail_is_a_complete_save() {
    let session = detailed_session();
    let mut wire = session.clone();
    let tail = SessionDetailTail {
        session_id: session.id,
        messages_from: 0,
        transcript_blocks_from: 0,
        prefix_signature: 0,
    };
    let mut bases = HashMap::new();
    splice_session_tail(&[], &mut bases, &mut wire, tail);

    assert!(wire.detail_loaded);
    assert_eq!(wire.messages.len(), session.messages.len());
}

#[test]
fn a_save_cannot_resurrect_pruned_archive_payloads() {
    let mut existing = detailed_session();
    existing.archived_at = Some(1);
    existing.transcript_blocks.push(TranscriptBlock {
        after_message: 1,
        turn_id: None,
        activities: vec![ActivityItem::new(
            None,
            crate::model::ActivityKind::Tool,
            "Ran tests",
            None,
            true,
        )],
    });
    existing.details_pruned = true;

    // The client hydrated before the sweep: its copy still carries the
    // stripped payloads.
    let mut incoming = existing.clone();
    incoming.details_pruned = false;
    incoming.transcript_blocks[0].activities[0].output = Some("big output".into());

    honor_details_pruned(&existing, &mut incoming);
    assert!(incoming.details_pruned);
    assert!(incoming.transcript_blocks[0].activities[0].output.is_none());

    // Unarchiving clears the marker so new work keeps its payloads.
    let mut unarchived = existing.clone();
    unarchived.archived_at = None;
    unarchived.transcript_blocks[0].activities[0].output = Some("fresh".into());
    honor_details_pruned(&existing, &mut unarchived);
    assert!(!unarchived.details_pruned);
    assert_eq!(
        unarchived.transcript_blocks[0].activities[0]
            .output
            .as_deref(),
        Some("fresh")
    );
}

#[test]
fn managed_goal_turn_has_one_claimant_across_clients() {
    let mut claims = HashMap::new();
    let session = Uuid::new_v4();
    let goal = Uuid::new_v4();
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    assert!(claim_managed_goal_turn(&mut claims, session, goal, first));
    assert!(!claim_managed_goal_turn(&mut claims, session, goal, first));
    assert!(claim_managed_goal_turn(&mut claims, session, goal, second));
    assert!(!claim_managed_goal_turn(&mut claims, session, goal, first));
    assert!(claim_managed_goal_turn(
        &mut claims,
        session,
        Uuid::new_v4(),
        first
    ));
    assert!(!claim_managed_goal_turn(&mut claims, session, goal, first));
}

/// The auth-status command reads the per-provider shared home — a
/// credential file under `sandbox-homes/<id>` flips the answer.
#[test]
fn sandbox_auth_status_reflects_the_provider_home() {
    let root = std::env::temp_dir().join(format!("waku-sandbox-auth-{}", Uuid::new_v4()));
    let backend = WakuBackend::new(
        DaemonSettingsStore::open(root.join("settings.json")).unwrap(),
        StateStore::daemon(root.join("app.db")),
    )
    .unwrap();
    let request = |command| waku_protocol::Request {
        request_id: Uuid::new_v4(),
        session_id: Uuid::nil(),
        runtime_id: Uuid::nil(),
        command,
    };

    let status = backend
        .handle(
            request(Command::SandboxAuthStatus {
                provider: ProviderKind::Devin,
            }),
            EventSink::detached(),
            None,
        )
        .unwrap();
    assert!(matches!(
        status,
        ResponsePayload::SandboxAuthStatus { signed_in: false }
    ));

    let creds = root.join("sandbox-homes/devin/.local/share/devin");
    std::fs::create_dir_all(&creds).unwrap();
    std::fs::write(creds.join("credentials.toml"), "[auth]\n").unwrap();
    let status = backend
        .handle(
            request(Command::SandboxAuthStatus {
                provider: ProviderKind::Devin,
            }),
            EventSink::detached(),
            None,
        )
        .unwrap();
    assert!(matches!(
        status,
        ResponsePayload::SandboxAuthStatus { signed_in: true }
    ));
    std::fs::remove_dir_all(&root).ok();
}

/// Sign-in resolves to the host-side `shuru run` argv the sign-in
/// terminal executes after preparing the real sandbox.
#[test]
#[ignore = "requires Shuru and provider sandbox assets"]
fn sandbox_sign_in_returns_the_guest_invocation() {
    crate::sandbox::shuru_binary().expect("Shuru must be installed for sandbox setup");
    let root = std::env::temp_dir().join(format!("waku-sandbox-signin-{}", Uuid::new_v4()));
    let backend = WakuBackend::new(
        DaemonSettingsStore::open(root.join("settings.json")).unwrap(),
        StateStore::daemon(root.join("app.db")),
    )
    .unwrap();
    let response = backend
        .handle(
            waku_protocol::Request {
                request_id: Uuid::new_v4(),
                session_id: Uuid::nil(),
                runtime_id: Uuid::nil(),
                command: Command::SandboxSignIn {
                    provider: ProviderKind::Devin,
                },
            },
            EventSink::detached(),
            None,
        )
        .unwrap();
    let ResponsePayload::SandboxSignIn { program, args, cwd } = response else {
        panic!("expected SandboxSignIn, got {response:?}");
    };
    assert_eq!(program, crate::sandbox::shuru_binary().unwrap());
    assert_eq!(cwd, root.join("sandbox-homes"));
    assert!(args.contains(&"HOME=/root".to_owned()));
    assert!(args.contains(&"--allow-host-writes".to_owned()));
    std::fs::remove_dir_all(&root).ok();
}

/// `agent create` stamps the sender's access posture on the spawned
/// task: sandboxed or supervised work stays contained even when the
/// child resolves another provider. The provider binary override points
/// at a missing path so the first prompt's launch fails deterministically
/// after the session persists, never reaching a real provider process.
#[test]
fn agent_create_inherits_the_senders_access_posture() {
    let root = std::env::temp_dir().join(format!("waku-agent-create-{}", Uuid::new_v4()));
    let project_dir = root.join("project");
    std::fs::create_dir_all(&project_dir).unwrap();
    let settings = DaemonSettingsStore::open(root.join("settings.json")).unwrap();
    let mut daemon_settings = settings.get();
    daemon_settings.provider_binary_overrides.insert(
        ProviderKind::Codex,
        root.join("missing-codex").display().to_string(),
    );
    settings.replace(daemon_settings).unwrap();
    let backend = WakuBackend::new(settings, StateStore::daemon(root.join("app.db"))).unwrap();
    let create = |sender: Option<Uuid>| {
        backend.create_agent_task(
            sender,
            AgentCreateSelection {
                provider: Some(ProviderKind::Codex),
                model: None,
                title: None,
                reasoning_effort: None,
                service_tier: None,
                context_window: None,
            },
            project_dir.clone(),
            AgentWorkspace::Local,
            None,
            "Summarize the diff".to_owned(),
            &EventSink::detached(),
        )
    };

    let mut sandboxed = AgentSession::new(Uuid::new_v4(), ProviderKind::Claude);
    sandboxed.runtime_mode = crate::model::RuntimeMode::FullAccess;
    sandboxed.environment = crate::model::SessionEnvironment::Sandbox;
    let sandboxed_id = sandboxed.id;
    backend.task_state.lock().sessions.push(sandboxed);
    assert!(create(Some(sandboxed_id)).is_err());
    {
        let state = backend.task_state.lock();
        let created = state
            .sessions
            .last()
            .expect("the spawned task persisted before the failed launch");
        assert_ne!(created.id, sandboxed_id);
        assert_eq!(created.spawn_group_root, Some(sandboxed_id));
        assert_eq!(created.provider, ProviderKind::Codex);
        assert_eq!(created.runtime_mode, crate::model::RuntimeMode::FullAccess);
        assert_eq!(
            created.environment(),
            crate::model::SessionEnvironment::Sandbox
        );
    }

    // A supervised sender cannot relax its spawned work into the more
    // permissive AutoAcceptEdits default.
    let mut supervised = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    supervised.runtime_mode = crate::model::RuntimeMode::Ask;
    let supervised_id = supervised.id;
    backend.task_state.lock().sessions.push(supervised);
    assert!(create(Some(supervised_id)).is_err());
    let child_id = {
        let state = backend.task_state.lock();
        let created = state.sessions.last().unwrap();
        assert_ne!(created.id, supervised_id);
        assert_eq!(created.spawn_group_root, Some(supervised_id));
        assert_eq!(created.runtime_mode, crate::model::RuntimeMode::Ask);
        assert_eq!(
            created.environment(),
            crate::model::SessionEnvironment::Local
        );
        created.id
    };
    assert!(create(Some(child_id)).is_err());
    assert_eq!(
        backend
            .task_state
            .lock()
            .sessions
            .last()
            .unwrap()
            .spawn_group_root,
        Some(supervised_id),
    );

    // Senderless creation (the automation scheduler's path) keeps the
    // ordinary defaults.
    assert!(create(None).is_err());
    {
        let state = backend.task_state.lock();
        let created = state.sessions.last().unwrap();
        assert_eq!(created.spawn_group_root, None);
        assert_eq!(
            created.runtime_mode,
            crate::model::RuntimeMode::AutoAcceptEdits
        );
        assert_eq!(
            created.environment(),
            crate::model::SessionEnvironment::Local
        );
    }
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn agent_create_trait_resolution() {
    let options = vec![
        ProviderModelOption::new("medium", "Medium"),
        ProviderModelOption::new("high", "High"),
    ];

    // An explicit id wins, even one the catalog does not list.
    assert_eq!(
        resolve_agent_trait(
            Some("xhigh".into()),
            Some("medium".into()),
            Some(&options),
            Some("medium"),
        ),
        Some("xhigh".into())
    );
    // An explicit "default" (or empty) selects the provider's own
    // default rather than inheriting.
    for value in ["default", ""] {
        assert_eq!(
            resolve_agent_trait(
                Some(value.into()),
                Some("high".into()),
                Some(&options),
                Some("medium"),
            ),
            None
        );
    }
    // An omitted field inherits a value the resolved model still lists.
    assert_eq!(
        resolve_agent_trait(None, Some("high".into()), Some(&options), Some("medium")),
        Some("high".into())
    );
    // An inherited value the model no longer lists falls back to the
    // model's own default, or nothing when it declares none.
    assert_eq!(
        resolve_agent_trait(None, Some("ultra".into()), Some(&options), Some("medium")),
        Some("medium".into())
    );
    assert_eq!(
        resolve_agent_trait(None, Some("ultra".into()), Some(&options), None),
        None
    );
    // A catalog entry without options cannot constrain inheritance.
    assert_eq!(
        resolve_agent_trait(None, Some("ultra".into()), Some(&[]), None),
        Some("ultra".into())
    );
    // No catalog entry at all behaves the same.
    assert_eq!(
        resolve_agent_trait(None, Some("ultra".into()), None, None),
        Some("ultra".into())
    );
}

#[test]
fn stale_runtime_projection_keeps_newer_transcript_cursor() {
    let runtime_id = Uuid::new_v4();
    let epoch = Uuid::new_v4();
    let mut existing = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    existing.status = SessionStatus::Working;
    existing.runtime_event_cursor = Some(crate::model::RuntimeEventCursor {
        runtime_id,
        epoch,
        sequence: 10,
    });
    existing.push_message(crate::model::MessageRole::Assistant, "complete so far");

    let mut stale = existing.clone();
    stale.title = "Renamed elsewhere".into();
    stale.messages.clear();
    stale.runtime_event_cursor = Some(crate::model::RuntimeEventCursor {
        runtime_id,
        epoch,
        sequence: 7,
    });

    assert!(session_projection_precedes(
        &existing,
        &stale,
        Some(runtime_id)
    ));
    merge_stale_session_metadata(&mut existing, stale);
    assert_eq!(existing.title, "Renamed elsewhere");
    assert_eq!(existing.messages.len(), 1);
    assert_eq!(existing.runtime_event_cursor.unwrap().sequence, 10);
}

#[test]
fn client_projection_cannot_replace_a_daemon_checkpoint() {
    let mut existing = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    existing.begin_turn("change it");
    existing.finish_active_turn(crate::model::TurnStatus::Completed);
    let checkpoint = Checkpoint {
        turn_count: 1,
        git_ref: "refs/waku/canonical".into(),
        status: CheckpointStatus::Ready,
        files: Vec::new(),
        additions: 0,
        deletions: 0,
        created_at: 1,
    };
    existing.turns[0].checkpoint = Some(checkpoint.clone());

    let mut incoming = existing.clone();
    incoming.turns[0].checkpoint = Some(Checkpoint {
        git_ref: "refs/waku/stale-client".into(),
        ..checkpoint.clone()
    });
    preserve_daemon_checkpoints(&existing, &mut incoming);

    assert_eq!(incoming.turns[0].checkpoint.as_ref(), Some(&checkpoint));
}

#[test]
fn a_parked_agent_prompt_mirrors_a_chip_then_cancels_cleanly() {
    let root = std::env::temp_dir().join(format!("waku-queue-{}", Uuid::new_v4()));
    let store = StateStore::daemon(root.join("app.db"));
    let mut state = PersistedState::fresh(root.join("repo"));
    // Unstarted drafts own no row; the session must exist on disk for
    // the backend to know it.
    state.sessions[0].begin_turn("seed");
    state.sessions[0].finish_active_turn(TurnStatus::Completed);
    store.save(&mut state).unwrap();
    let session_id = state.sessions[0].id;
    let backend = WakuBackend::new(
        DaemonSettingsStore::open(root.join("settings.json")).unwrap(),
        store,
    )
    .unwrap();

    // A working session parks the prompt — no runtime runs in the test,
    // so the queuedMessagesChanged broadcast is skipped but the mirror
    // still lands in the session document.
    let _ = backend
        .agent
        .note_driver_event(session_id, &DriverEvent::TurnStarted);
    backend
        .queue_agent_prompt(
            session_id,
            "agent follow-up".into(),
            None,
            &EventSink::detached(),
        )
        .unwrap();

    {
        let mut locked = backend.task_state.lock();
        let session = locked
            .sessions
            .iter_mut()
            .find(|session| session.id == session_id)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        assert_eq!(session.queued_messages.len(), 1);
        assert!(session.queued_messages[0].is_agent_owned());
        assert_eq!(session.queued_messages[0].content, "agent follow-up");
    }

    // A fresh daemon's memory holds nothing; the document rebuilds the
    // parked prompt.
    backend.agent.clear_session(session_id);
    rehydrate_agent_queue(
        &backend.agent,
        &backend.task_state,
        &backend.task_store,
        session_id,
    );
    let restored = backend.agent.pop_queued(session_id).unwrap();
    assert_eq!(restored.prompt, "agent follow-up");
    assert!(restored.queued_id.is_some());

    // Cancel drops the memory entry and the mirrored chip.
    backend.agent.clear_session(session_id);
    let queued_id = restored.queued_id.unwrap();
    rehydrate_agent_queue(
        &backend.agent,
        &backend.task_state,
        &backend.task_store,
        session_id,
    );
    let result = backend
        .cancel_queued_prompt(session_id, queued_id, &EventSink::detached())
        .unwrap();
    assert!(matches!(result, ResponsePayload::Ack));
    assert!(backend.agent.pop_queued(session_id).is_none());
    {
        let mut locked = backend.task_state.lock();
        let session = locked
            .sessions
            .iter_mut()
            .find(|session| session.id == session_id)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        assert!(session.queued_messages.is_empty());
    }

    // Cancelling a client-owned entry is refused.
    let mut locked = backend.task_state.lock();
    let session = locked
        .sessions
        .iter_mut()
        .find(|session| session.id == session_id)
        .unwrap();
    session
        .queued_messages
        .push(crate::model::QueuedMessage::new("mine"));
    let user_id = session.queued_messages[0].id;
    drop(locked);
    assert!(
        backend
            .cancel_queued_prompt(session_id, user_id, &EventSink::detached())
            .is_err()
    );

    std::fs::remove_dir_all(root).ok();
}

/// A queued follow-up drains under its chip's id, so the same write
/// that records the delivery retires the parked entry. Without the
/// consumption the document keeps the chip — the next hydrate drains it
/// again and the prompt arrives twice.
#[test]
fn a_delivered_follow_up_leaves_the_persisted_queue() {
    let root = std::env::temp_dir().join(format!("waku-queue-{}", Uuid::new_v4()));
    let store = StateStore::daemon(root.join("app.db"));
    let mut state = PersistedState::fresh(root.join("repo"));
    state.sessions[0].begin_turn("seed");
    state.sessions[0].finish_active_turn(TurnStatus::Completed);
    state.sessions[0]
        .queued_messages
        .push(crate::model::QueuedMessage::new("follow up"));
    let queued_id = state.sessions[0].queued_messages[0].id;
    store.save(&mut state).unwrap();
    let session_id = state.sessions[0].id;
    let task_state = Arc::new(Mutex::new(state));
    let task_store = Arc::new(store);

    record_boss_event(
        &task_state,
        &task_store,
        session_id,
        &DriverEvent::PromptSubmitted {
            message: "follow up".into(),
            turn_id: Uuid::new_v4(),
            message_id: queued_id,
            sent_by_task: None,
            hidden: false,
            report_trigger: None,
            reference_context: None,
        },
    )
    .unwrap();

    {
        let locked = task_state.lock();
        let session = &locked.sessions[0];
        assert!(session.queued_messages.is_empty());
        assert_eq!(session.messages.last().unwrap().id, queued_id);
    }

    // The write already landed: a restart hydrates no parked entry.
    let detail = task_store.load_session_detail(session_id).unwrap().unwrap();
    assert!(detail.queued_messages.is_empty());

    std::fs::remove_dir_all(root).ok();
}

#[test]
fn client_saves_cannot_resurrect_or_erase_daemon_queue_entries() {
    let mut existing = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let mut agent_entry = crate::model::QueuedMessage::agent("parked", None);
    agent_entry.created_at = 20;
    let mut user_entry = crate::model::QueuedMessage::new("mine");
    user_entry.created_at = 10;
    existing.queued_messages = vec![user_entry.clone(), agent_entry.clone()];

    // Stale path: a client projection still holding a delivered agent
    // chip must not re-add it — rehydration would deliver it twice.
    let daemon_copy_without_agent = {
        let mut copy = existing.clone();
        copy.queued_messages
            .retain(|queued| !queued.is_agent_owned());
        copy
    };
    let mut resurrecting = daemon_copy_without_agent.clone();
    merge_stale_session_metadata(&mut resurrecting, existing.clone());
    assert!(
        resurrecting
            .queued_messages
            .iter()
            .all(|queued| !queued.is_agent_owned()),
        "a stale client save must not resurrect a daemon-owned entry"
    );

    // Fresh path: a projection written before the mirror arrived keeps
    // the daemon's parked entry instead of erasing it wholesale.
    let mut fresh = daemon_copy_without_agent.clone();
    preserve_daemon_queued_messages(&existing, &mut fresh);
    assert_eq!(
        fresh.queued_messages,
        vec![user_entry, agent_entry],
        "the daemon's agent slice survives a fresh client save"
    );
}

#[test]
fn a_managed_merge_drops_client_removed_queue_entries() {
    let mut existing = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let agent_entry = crate::model::QueuedMessage::agent("parked", None);
    let user_entry = crate::model::QueuedMessage::new("mine");
    existing.queued_messages = vec![user_entry, agent_entry.clone()];

    // Every client save of a managed session takes this path: the
    // projection that dropped its own follow-up is a removal, and the
    // stored copy must drop it too or the chip resurrects when the
    // session next hydrates.
    let mut removal = existing.clone();
    removal
        .queued_messages
        .retain(|queued| queued.is_agent_owned());
    merge_stale_session_metadata(&mut existing, removal);
    assert_eq!(existing.queued_messages, vec![agent_entry.clone()]);

    // A skeleton carries no queue truth — its cleared slice must not
    // strip a user entry the client still holds.
    let mut skeleton = existing.clone();
    skeleton.detail_loaded = false;
    skeleton.queued_messages.clear();
    existing
        .queued_messages
        .push(crate::model::QueuedMessage::new("queued later"));
    merge_stale_session_metadata(&mut existing, skeleton);
    assert_eq!(existing.queued_messages.len(), 2);
    assert_eq!(existing.queued_messages[0], agent_entry);
}

#[test]
fn a_stale_client_save_cannot_unarchive_a_managed_session() {
    let mut existing = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    existing.boss_managed = true;
    existing.archived_at = Some(1_000);
    existing.updated_at = 1_000;

    // A rotation archived the chat at 1_000; a client still holding the
    // pre-rotation copy writes it back under a newer stamp.
    let mut stale = existing.clone();
    stale.archived_at = None;
    stale.updated_at = 2_000;
    merge_stale_session_metadata(&mut existing, stale);
    assert_eq!(existing.archived_at, Some(1_000));
    assert_eq!(existing.updated_at, 2_000);

    // A fresh archive still lands.
    let mut existing = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    existing.boss_managed = true;
    let mut incoming = existing.clone();
    incoming.archived_at = Some(3_000);
    incoming.updated_at = existing.updated_at + 1;
    merge_stale_session_metadata(&mut existing, incoming);
    assert_eq!(existing.archived_at, Some(3_000));
}

#[test]
fn expired_archives_are_purged_when_state_loads() {
    let root = std::env::temp_dir().join(format!("waku-archive-{}", Uuid::new_v4()));
    let store = StateStore::daemon(root.join("app.db"));
    let mut state = PersistedState::fresh(root.join("repo"));
    let expired_id = state.sessions[0].id;
    state.sessions[0].begin_turn("expired archive");
    state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
    state.sessions[0].archived_at =
        Some(crate::model::unix_time() - ARCHIVED_SESSION_RETENTION_SECONDS - 1);

    let project_id = state.projects[0].id;
    let mut recent = AgentSession::new(project_id, ProviderKind::Codex);
    recent.begin_turn("recent archive");
    recent.finish_active_turn(crate::model::TurnStatus::Completed);
    recent.archived_at = Some(crate::model::unix_time());
    let recent_id = recent.id;
    state.push_session(recent);

    let mut active = AgentSession::new(project_id, ProviderKind::Codex);
    active.begin_turn("still active");
    active.finish_active_turn(crate::model::TurnStatus::Completed);
    let active_id = active.id;
    state.push_session(active);
    store.save(&mut state).unwrap();

    let backend = WakuBackend::new(
        DaemonSettingsStore::open(root.join("settings.json")).unwrap(),
        store,
    )
    .unwrap();
    let remaining = backend.task_state.lock().sessions.clone();
    assert!(
        !remaining.iter().any(|session| session.id == expired_id),
        "an archive past the retention window is removed on load"
    );
    assert!(
        remaining
            .iter()
            .any(|session| session.id == recent_id && session.archived_at.is_some()),
        "a recent archive survives the sweep and stays archived"
    );
    assert!(remaining.iter().any(|session| session.id == active_id));

    // The row is gone from storage too, so it cannot come back.
    let reloaded = StateStore::daemon(root.join("app.db")).load().unwrap();
    assert!(
        !reloaded
            .sessions
            .iter()
            .any(|session| session.id == expired_id)
    );

    std::fs::remove_dir_all(root).ok();
}

#[test]
fn incoming_transfer_materializes_a_quarantined_session() {
    let root = std::env::temp_dir().join(format!("waku-transfer-{}", Uuid::new_v4()));
    let share_dir = root.join("share");
    let store = Arc::new(StateStore::daemon(root.join("app.db")));
    let task_state = Arc::new(Mutex::new(PersistedState::fresh(root.join("repo"))));
    {
        let mut state = task_state.lock();
        state.last_provider = ProviderKind::Grok;
        state.last_model = Some("grok-code-fast-1".into());
    }
    let transfer = waku_protocol::friends::TransferInfo {
        id: Uuid::new_v4(),
        direction: waku_protocol::friends::TransferDirection::Incoming,
        peer_id: "peer".into(),
        peer_name: "maya".into(),
        // The sender's display title — not the payload's file name.
        title: "new season mockups".into(),
        file_name: Some("design.pdf".into()),
        note: Some("here's the new mockups".into()),
        status: waku_protocol::friends::TransferStatus::Done,
        bytes_done: 12,
        bytes_total: 12,
        dest_dir: Some(share_dir.join("transfers/x")),
        session_id: None,
    };
    let payload_file = share_dir.join("transfers/x/design.pdf");
    std::fs::create_dir_all(payload_file.parent().unwrap()).unwrap();
    std::fs::write(&payload_file, b"hello world!").unwrap();

    let session_id =
        create_transfer_session(&task_state, &store, &share_dir, &transfer, "maya").unwrap();

    {
        let state = task_state.lock();
        let project = state
            .projects
            .iter()
            .find(|project| project.is_friends())
            .expect("the pooled Friends project");
        assert_eq!(project.name, "Friends");
        assert_eq!(project.path, share_dir);
        let session = state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .expect("the transfer's session");
        assert!(session.quarantined, "received files start untrusted");
        assert!(
            session.environment().is_sandbox(),
            "received files run in the sandbox VM once trusted"
        );
        assert_eq!(session.status, SessionStatus::Idle);
        assert_eq!(session.provider, ProviderKind::Grok);
        assert_eq!(session.model.as_deref(), Some("grok-code-fast-1"));
        assert!(!session.provider_locked());
        assert!(session.can_choose_model(ProviderKind::Claude));
        assert_eq!(session.project_id, project.id);
        assert_eq!(session.title, "new season mockups");
        assert_eq!(session.friend_peer_id.as_deref(), Some("peer"));
        assert_eq!(session.friend_peer_name.as_deref(), Some("maya"));
        let receipt = &session.turns[0];
        assert_eq!(receipt.status, crate::model::TurnStatus::Completed);
        // Note and receipt are assistant messages — bot-style blocks,
        // not a sent bubble — with the note above the delivery details.
        assert!(
            session
                .messages
                .iter()
                .all(|message| message.role == crate::model::MessageRole::Assistant)
        );
        let note_index = session
            .messages
            .iter()
            .position(|message| message.content == "here's the new mockups")
            .expect("the sender's note message");
        let receipt_index = session
            .messages
            .iter()
            .position(|message| message.content.contains("transfers/x"))
            .expect("the delivery receipt message");
        assert!(note_index < receipt_index, "the note lands above the file");
        // The receipt carries the structured payload manifest alongside
        // the plain text the model and older clients still read.
        let Some(crate::model::TranscriptNotice::TransferReceived {
            peer_name,
            title,
            path,
            is_dir,
            is_image,
            size_bytes,
            entries,
            entry_count,
        }) = &session.messages[receipt_index].notice
        else {
            panic!("the receipt carries a TransferReceived notice");
        };
        assert_eq!(peer_name, "maya");
        assert_eq!(title, "design.pdf");
        assert_eq!(*path, payload_file);
        assert!(!is_dir);
        assert!(!is_image);
        assert_eq!(*size_bytes, 12);
        assert!(entries.is_empty());
        assert_eq!(*entry_count, 0);
    }

    // A folder payload's notice lists its children, directories first.
    let folder_dir = share_dir.join("transfers/y/mockups");
    std::fs::create_dir_all(folder_dir.join("sub")).unwrap();
    std::fs::write(folder_dir.join("b.txt"), b"bb").unwrap();
    std::fs::write(folder_dir.join("a.txt"), b"a").unwrap();
    let second = waku_protocol::friends::TransferInfo {
        id: Uuid::new_v4(),
        title: "mockups folder".into(),
        file_name: Some("mockups".into()),
        dest_dir: Some(share_dir.join("transfers/y")),
        ..transfer.clone()
    };
    let second_id =
        create_transfer_session(&task_state, &store, &share_dir, &second, "maya").unwrap();
    {
        let state = task_state.lock();
        // Every sender pools into the one Friends project.
        assert_eq!(
            state
                .projects
                .iter()
                .filter(|project| project.path == share_dir)
                .count(),
            1
        );
        let session = state
            .sessions
            .iter()
            .find(|session| session.id == second_id)
            .expect("the folder transfer's session");
        let receipt = session
            .messages
            .iter()
            .find(|message| message.notice.is_some())
            .expect("the folder receipt");
        let Some(crate::model::TranscriptNotice::TransferReceived {
            path,
            is_dir,
            is_image,
            entries,
            entry_count,
            ..
        }) = &receipt.notice
        else {
            unreachable!();
        };
        assert_eq!(*path, folder_dir);
        assert!(*is_dir);
        assert!(!is_image);
        assert_eq!(*entry_count, 3);
        let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["sub", "a.txt", "b.txt"]);
        assert!(entries[0].is_dir);
        assert_eq!(entries[1].size_bytes, 1);
    }

    // The flag survives a reload — quarantine isn't a runtime accident.
    // It lives in the session detail, so the list skeleton reads false
    // and hydrate restores the persisted value.
    let reload_store = StateStore::daemon(root.join("app.db"));
    let mut reloaded = reload_store.load().unwrap();
    let index = reloaded
        .sessions
        .iter()
        .position(|session| session.id == session_id)
        .unwrap();
    assert!(!reloaded.sessions[index].quarantined);
    assert!(!reloaded.sessions[index].environment().is_sandbox());
    reload_store.hydrate(&mut reloaded.sessions[index]).unwrap();
    assert!(reloaded.sessions[index].quarantined);
    assert!(reloaded.sessions[index].environment().is_sandbox());
    let context = reloaded.sessions[index]
        .take_provider_context()
        .expect("received transfer context");
    assert!(context.contains("here's the new mockups"));
    assert!(context.contains("transfers/x"));
    assert!(context.contains("design.pdf"));

    std::fs::remove_dir_all(root).ok();
}

#[test]
fn incoming_chat_materializes_a_session() {
    let root = std::env::temp_dir().join(format!("waku-chat-{}", Uuid::new_v4()));
    let share_dir = root.join("share");
    let store = Arc::new(StateStore::daemon(root.join("app.db")));
    let task_state = Arc::new(Mutex::new(PersistedState::fresh(root.join("repo"))));

    let session_id = create_chat_session(
        &task_state,
        &store,
        &share_dir,
        &crate::share::ChatDelivery {
            peer_id: "peer".into(),
            peer_name: "maya".into(),
            title: "shipping the update tonight".into(),
            text: "shipping the update tonight — changelog attached".into(),
        },
    )
    .unwrap();

    let state = task_state.lock();
    let session = state
        .sessions
        .iter()
        .find(|session| session.id == session_id)
        .expect("the message's session");
    let project_id = state
        .projects
        .iter()
        .find(|project| project.is_friends())
        .expect("the pooled Friends project")
        .id;
    assert_eq!(
        state
            .projects
            .iter()
            .find(|project| project.id == project_id)
            .map(|project| project.name.as_str()),
        Some("Friends")
    );
    assert_eq!(session.project_id, project_id);
    assert_eq!(session.friend_peer_id.as_deref(), Some("peer"));
    assert_eq!(session.friend_peer_name.as_deref(), Some("maya"));
    // The sender owns the title — it names what was sent, not the peer.
    assert_eq!(session.title, "shipping the update tonight");
    assert_eq!(session.status, SessionStatus::Idle);
    // A message has nothing to quarantine or sandbox — it is just an
    // idle chat holding the friend's text as an agent reply.
    assert!(!session.quarantined);
    assert!(!session.sandboxed);
    assert_eq!(session.messages.len(), 1);
    assert_eq!(
        session.messages[0].role,
        crate::model::MessageRole::Assistant
    );
    assert_eq!(
        session.messages[0].content,
        "shipping the update tonight — changelog attached"
    );
    assert!(session.provider_cursor.is_none());
    drop(state);

    // The first local provider has no native history. Its context must survive
    // a restart and reach the first prompt without changing the visible text.
    let reload_store = StateStore::daemon(root.join("app.db"));
    let mut reloaded = reload_store.load().unwrap();
    let session = reloaded.session_mut(session_id).unwrap();
    reload_store.hydrate(session).unwrap();
    let context = session.take_provider_context().expect("received context");
    assert!(context.contains("maya"));
    assert!(context.contains("shipping the update tonight — changelog attached"));
    assert!(context.contains("third-party reference material"));
    assert_eq!(session.messages.len(), 1);
    session.begin_turn("the first attempt");
    session.finish_active_turn(TurnStatus::Interrupted);
    assert_eq!(
        session.take_provider_context().as_deref(),
        Some(context.as_str())
    );
    session.begin_turn("try again");
    session.mark_active_turn_provider_started();
    assert!(session.take_provider_context().is_none());

    // A second message reuses the same friend project; a different
    // sender still lands in the same Friends project.
    create_chat_session(
        &task_state,
        &store,
        &share_dir,
        &crate::share::ChatDelivery {
            peer_id: "peer".into(),
            peer_name: "maya".into(),
            title: "and the pdf".into(),
            text: "and the pdf".into(),
        },
    )
    .unwrap();
    create_chat_session(
        &task_state,
        &store,
        &share_dir,
        &crate::share::ChatDelivery {
            peer_id: "peer-2".into(),
            peer_name: "kai".into(),
            title: "re: deployment".into(),
            text: "did the deploy land?".into(),
        },
    )
    .unwrap();
    {
        let state = task_state.lock();
        assert_eq!(
            state
                .projects
                .iter()
                .filter(|project| project.is_friends())
                .count(),
            1
        );
        assert_eq!(
            state
                .projects
                .iter()
                .filter(|project| project.path == share_dir)
                .count(),
            1
        );
        let kai = state
            .sessions
            .iter()
            .find(|session| session.friend_peer_id.as_deref() == Some("peer-2"))
            .expect("kai's session");
        assert_eq!(kai.friend_peer_name.as_deref(), Some("kai"));
        assert_eq!(kai.project_id, project_id);
    }

    // A display-name change on the next delivery relabels the
    // sender's earlier sessions too.
    create_chat_session(
        &task_state,
        &store,
        &share_dir,
        &crate::share::ChatDelivery {
            peer_id: "peer".into(),
            peer_name: "maya r.".into(),
            title: "one more".into(),
            text: "one more".into(),
        },
    )
    .unwrap();
    let state = task_state.lock();
    assert!(
        state
            .sessions
            .iter()
            .filter(|session| session.friend_peer_id.as_deref() == Some("peer"))
            .all(|session| session.friend_peer_name.as_deref() == Some("maya r."))
    );
    drop(state);

    std::fs::remove_dir_all(root).ok();
}

#[test]
fn removing_a_parent_removes_its_side_chats() {
    let root = std::env::temp_dir().join(format!("waku-side-chats-{}", Uuid::new_v4()));
    let store = StateStore::daemon(root.join("app.db"));
    let mut state = PersistedState::fresh(root.join("repo"));
    let parent_id = state.sessions[0].id;
    state.sessions[0].begin_turn("parent");
    state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);

    let project_id = state.projects[0].id;
    let mut side_chat = AgentSession::new(project_id, ProviderKind::Codex);
    side_chat.side_chat_of = Some(parent_id);
    side_chat.begin_turn("side prompt");
    side_chat.finish_active_turn(crate::model::TurnStatus::Completed);
    let side_chat_id = side_chat.id;
    state.push_session(side_chat);
    // A sibling in the same project stays — the cascade follows
    // `side_chat_of`, not shared lineage.
    let mut sibling = AgentSession::new(project_id, ProviderKind::Codex);
    sibling.begin_turn("sibling");
    sibling.finish_active_turn(crate::model::TurnStatus::Completed);
    let sibling_id = sibling.id;
    state.push_session(sibling);
    store.save(&mut state).unwrap();

    let backend = WakuBackend::new(
        DaemonSettingsStore::open(root.join("settings.json")).unwrap(),
        store,
    )
    .unwrap();
    backend.remove_session(parent_id).unwrap();
    let remaining = backend
        .task_state
        .lock()
        .sessions
        .iter()
        .map(|session| session.id)
        .collect::<Vec<_>>();
    assert_eq!(remaining, vec![sibling_id]);

    // The cascade is durable: the tombstone also keeps a stale client
    // save from resurrecting the child.
    let reloaded = StateStore::daemon(root.join("app.db")).load().unwrap();
    assert!(
        !reloaded
            .sessions
            .iter()
            .any(|session| session.id == side_chat_id)
    );

    std::fs::remove_dir_all(root).ok();
}

#[test]
fn removing_a_project_removes_its_tasks_and_blocks_stale_saves() {
    let root = std::env::temp_dir().join(format!("waku-remove-project-{}", Uuid::new_v4()));
    let store = StateStore::daemon(root.join("app.db"));
    let mut state = PersistedState::fresh(root.join("repo"));
    let project = state.projects[0].clone();
    state.sessions[0].begin_turn("remove me");
    state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
    let parent = state.sessions[0].clone();
    let mut side_chat = AgentSession::new(project.id, ProviderKind::Codex);
    side_chat.side_chat_of = Some(parent.id);
    side_chat.begin_turn("side prompt");
    side_chat.finish_active_turn(crate::model::TurnStatus::Completed);
    state.push_session(side_chat);
    let other_project = Project::from_path(root.join("other"));
    let mut other_session = AgentSession::new(other_project.id, ProviderKind::Codex);
    other_session.begin_turn("keep me");
    other_session.finish_active_turn(crate::model::TurnStatus::Completed);
    state.projects.push(other_project.clone());
    state.push_session(other_session.clone());
    store.save(&mut state).unwrap();

    let backend = WakuBackend::new(
        DaemonSettingsStore::open(root.join("settings.json")).unwrap(),
        store,
    )
    .unwrap();
    backend.remove_project(project.id).unwrap();
    {
        let state = backend.task_state.lock();
        assert_eq!(
            state
                .projects
                .iter()
                .map(|project| project.id)
                .collect::<Vec<_>>(),
            vec![other_project.id]
        );
        assert_eq!(
            state
                .sessions
                .iter()
                .map(|session| session.id)
                .collect::<Vec<_>>(),
            vec![other_session.id]
        );
    }

    let stale = backend
        .handle(
            waku_protocol::Request {
                request_id: Uuid::new_v4(),
                session_id: Uuid::nil(),
                runtime_id: Uuid::nil(),
                command: Command::SaveTaskState {
                    projects: vec![project.clone(), other_project.clone()],
                    live_session_ids: vec![parent.id, other_session.id],
                    sessions: vec![parent.clone(), other_session.clone()],
                    session_tails: Vec::new(),
                },
            },
            EventSink::detached(),
            None,
        )
        .unwrap();
    assert!(matches!(stale, ResponsePayload::TaskStateSaved { .. }));
    {
        let state = backend.task_state.lock();
        assert_eq!(
            state
                .projects
                .iter()
                .map(|project| project.id)
                .collect::<Vec<_>>(),
            vec![other_project.id]
        );
        assert_eq!(
            state
                .sessions
                .iter()
                .map(|session| session.id)
                .collect::<Vec<_>>(),
            vec![other_session.id]
        );
    }

    std::fs::remove_dir_all(root).ok();
}

#[test]
fn response_fork_titles_follow_one_numbered_sequence() {
    assert_eq!(
        next_response_fork_title("Fix the bug", ["Fix the bug"]),
        "Fix the bug (2)"
    );
    assert_eq!(
        next_response_fork_title(
            "Fix the bug (2)",
            ["Fix the bug", "Fix the bug (2)", "Fix the bug (4)"]
        ),
        "Fix the bug (5)"
    );
    assert_eq!(
        next_response_fork_title("Plan (2026)", ["Plan (2026)"]),
        "Plan (2026) (2)"
    );
}

#[test]
fn message_rewind_requires_a_settled_user_turn_and_provider_cursor() {
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.begin_turn("change it");
    session.mark_active_turn_provider_started();
    session.provider_cursor = Some(ProviderResumeCursor::Codex {
        thread_id: "thread".into(),
    });
    session.finish_active_turn(crate::model::TurnStatus::Completed);

    assert!(validate_message_rewind(&session, 1).is_ok());

    let mut busy = session.clone();
    busy.status = SessionStatus::Working;
    assert!(validate_message_rewind(&busy, 1).is_err());

    let mut missing_cursor = session.clone();
    missing_cursor.provider_cursor = None;
    assert!(validate_message_rewind(&missing_cursor, 1).is_err());

    let mut missing_message = session;
    missing_message.messages.clear();
    assert!(validate_message_rewind(&missing_message, 1).is_err());
}

#[test]
fn wire_event_round_trip_preserves_ordered_delta_payload() {
    let wire = event_to_wire(DriverEvent::TextDelta("hello".into())).unwrap();
    assert_eq!(wire.kind, "textDelta");
    assert!(matches!(
        event_from_wire(wire).unwrap(),
        DriverEvent::TextDelta(text) if text == "hello"
    ));
}

#[test]
fn wire_event_round_trip_preserves_prompt_submission_identity() {
    let turn_id = Uuid::new_v4();
    let message_id = Uuid::new_v4();
    let wire = event_to_wire(DriverEvent::PromptSubmitted {
        message: "ship it".into(),
        turn_id,
        message_id,
        sent_by_task: None,
        hidden: false,
        report_trigger: None,
        reference_context: None,
    })
    .unwrap();
    assert_eq!(wire.kind, "promptSubmitted");
    assert_eq!(wire.payload["message"], "ship it");
    assert_eq!(wire.payload["turnId"], turn_id.to_string());
    assert_eq!(wire.payload["messageId"], message_id.to_string());
    assert!(matches!(
        event_from_wire(wire).unwrap(),
        DriverEvent::PromptSubmitted { message, turn_id: decoded_turn, message_id: decoded_message, .. }
            if message == "ship it" && decoded_turn == turn_id && decoded_message == message_id
    ));
}

#[test]
fn wire_event_round_trip_preserves_agent_provenance() {
    let sender = Uuid::new_v4();
    let wire = event_to_wire(DriverEvent::PromptSubmitted {
        message: "from another task".into(),
        turn_id: Uuid::new_v4(),
        message_id: Uuid::new_v4(),
        sent_by_task: Some(sender),
        hidden: false,
        report_trigger: None,
        reference_context: None,
    })
    .unwrap();
    assert_eq!(wire.payload["sentByTask"], sender.to_string());
    assert!(matches!(
        event_from_wire(wire).unwrap(),
        DriverEvent::PromptSubmitted { sent_by_task: Some(decoded), .. } if decoded == sender
    ));

    // An older daemon's payload lacks the field and still decodes.
    let wire = WireDriverEvent::new(
        "promptSubmitted",
        json!({
            "message": "old",
            "turnId": Uuid::new_v4(),
            "messageId": Uuid::new_v4(),
        }),
    );
    assert!(matches!(
        event_from_wire(wire).unwrap(),
        DriverEvent::PromptSubmitted {
            sent_by_task: None,
            ..
        }
    ));
    let wire = WireDriverEvent::new("steerAccepted", json!({ "message": "old" }));
    assert!(matches!(
        event_from_wire(wire).unwrap(),
        DriverEvent::SteerAccepted {
            sent_by_task: None,
            ..
        }
    ));
}

#[test]
fn an_agent_can_request_a_project_map_and_get_an_explicit_local_fallback() {
    let root = std::env::temp_dir().join(format!("waku-repo-map-{}", Uuid::new_v4()));
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("src/cache.rs"),
        "// Refreshes cached credentials after a token expires.\npub fn refresh_cache() {}\n",
    )
    .unwrap();
    let settings = DaemonSettingsStore::open(root.join("settings.json")).unwrap();
    let backend = WakuBackend::new(settings, StateStore::daemon(root.join("app.db"))).unwrap();
    let session_id = Uuid::new_v4();

    // What spawn_runtime records for an active agent session.
    {
        let mut maps = backend.repo_maps.0.lock();
        maps.sessions.insert(session_id, root.clone());
        maps.indexes.insert(
            root.clone(),
            crate::repo_map::RepoMapIndex::scan(&root).unwrap(),
        );
    }

    let ResponsePayload::AgentProjectMap { result } = backend
        .agent_project_map(
            Some(session_id),
            "refresh credentials",
            None,
            Some(128),
            ProjectMapIntent::Change,
            &["refresh_cache".to_owned()],
            &[],
        )
        .unwrap()
    else {
        panic!("expected an on-demand project map response");
    };
    assert_eq!(result.ranking, ProjectMapRanking::LocalFallback);
    assert!(result.fallback_reason.is_some());
    assert_eq!(result.candidates_considered, 1);
    assert!(result.text.starts_with("src/cache.rs:2\n"));
    assert!(result.text.contains("Refreshes cached credentials"));
    assert!(result.estimated_tokens <= 128);
}

#[test]
fn project_map_ranking_uses_jev_confidence_and_keeps_overflow_paths() {
    let candidates = crate::repo_map::CandidateSet {
        candidates: vec![
            crate::repo_map::MapCandidate {
                path: "src/low.rs".to_owned(),
                evidence: String::new(),
                local_score: 1,
            },
            crate::repo_map::MapCandidate {
                path: "src/high.rs".to_owned(),
                evidence: String::new(),
                local_score: 0,
            },
        ],
        omitted: 1,
        indexed_files: 3,
        omitted_paths: vec!["src/overflow.rs".to_owned()],
    };
    let evaluation = Evaluation {
        model: "test".to_owned(),
        answers: BTreeMap::from([
            ("candidate_000".to_owned(), EvalAnswer::Noul { noul: 0.2 }),
            ("candidate_001".to_owned(), EvalAnswer::Noul { noul: 0.9 }),
        ]),
        usage: Default::default(),
        latency_ms: 0,
        provider_metadata: None,
    };

    let (selected, other) = rank_project_map_candidates(&candidates, &evaluation).unwrap();
    assert_eq!(selected, vec!["src/high.rs"]);
    assert_eq!(other, vec!["src/low.rs", "src/overflow.rs"]);
}

#[test]
fn project_map_candidate_ranking_rejects_missing_or_invalid_judgments() {
    let candidates = crate::repo_map::CandidateSet {
        candidates: vec![crate::repo_map::MapCandidate {
            path: "src/file.rs".to_owned(),
            evidence: String::new(),
            local_score: 0,
        }],
        omitted: 0,
        indexed_files: 1,
        omitted_paths: Vec::new(),
    };
    for noul in [None, Some(f64::NAN), Some(1.1)] {
        let answers = noul
            .map(|noul| BTreeMap::from([("candidate_000".to_owned(), EvalAnswer::Noul { noul })]))
            .unwrap_or_default();
        let evaluation = Evaluation {
            model: "test".to_owned(),
            answers,
            usage: Default::default(),
            latency_ms: 0,
            provider_metadata: None,
        };
        assert!(rank_project_map_candidates(&candidates, &evaluation).is_none());
    }
}

#[test]
fn project_map_paths_must_stay_inside_the_workspace() {
    assert_eq!(
        validate_workspace_relative_path(Path::new("src/auth")).unwrap(),
        PathBuf::from("src/auth")
    );
    assert!(validate_workspace_relative_path(Path::new("../outside")).is_err());
    assert!(validate_workspace_relative_path(Path::new("src/../../outside")).is_err());
    assert!(validate_workspace_relative_path(Path::new("src\\..\\..\\outside")).is_err());
    assert!(validate_workspace_relative_path(Path::new("/tmp/outside")).is_err());
}

/// Records the commands a session's driver receives — the steer path's
/// only observable effect before the provider echoes.
#[derive(Default)]
struct CaptureDriver {
    prompts: Mutex<Vec<String>>,
    steers: Mutex<Vec<String>>,
    shutdowns: Mutex<u32>,
    cancels: Mutex<u32>,
    /// Options the driver took via `apply_options` — empty when the
    /// capture refuses them, matching providers that cannot retune live.
    options: Mutex<Vec<crate::driver::SessionOptions>>,
    applies_options: bool,
    surface_delivery: crate::driver::AgentSurfaceDelivery,
    cannot_steer: bool,
}

impl crate::driver::DriverControl for CaptureDriver {
    fn prompt(&self, prompt: String) {
        self.prompts.lock().push(prompt);
    }
    fn begin_shutdown(&self) {
        *self.shutdowns.lock() += 1;
    }
    fn supports_steer(&self) -> bool {
        !self.cannot_steer
    }
    fn agent_surface_delivery(&self) -> crate::driver::AgentSurfaceDelivery {
        self.surface_delivery
    }
    fn steer(&self, prompt: String) {
        self.steers.lock().push(prompt);
    }
    fn respond(&self, _request_id: String, _option_id: String) {}
    fn rollback(
        &self,
        _turns: usize,
    ) -> anyhow::Result<Option<waku_protocol::model::ProviderResumeCursor>> {
        Ok(None)
    }
    fn cancel(&self) {
        *self.cancels.lock() += 1;
    }
    fn apply_options(&self, options: crate::driver::SessionOptions) -> bool {
        if !self.applies_options {
            return false;
        }
        self.options.lock().push(options);
        true
    }
}

fn confirm_memory_proposal(
    backend: &WakuBackend,
    session: Uuid,
    result: waku_protocol::boss::BossResult,
) -> waku_protocol::boss::BossResult {
    use waku_protocol::boss::{BossOperation, BossResult, MemoryOperation};
    let BossResult::Memory {
        proposal: Some(proposal),
        recorded: None,
        ..
    } = result
    else {
        panic!("expected a proposal")
    };
    backend
        .handle_boss_operation(
            Some(session),
            BossOperation::Memory {
                operation: MemoryOperation::Confirm {
                    proposal_id: serde_json::from_value(proposal["id"].clone()).unwrap(),
                },
            },
            &EventSink::detached(),
        )
        .unwrap()
}

/// A task agent's first context steer carries the `<project-memory>` block
/// — the `goddard-agent memory` instructions plus the project bucket's
/// compacted overview — once per runtime, and only for sessions whose
/// launch recorded the memory surface. Legacy `.goddard/memory` files are
/// never the source: their raw text must not leak into the block.
#[test]
fn the_first_prompt_carries_bounded_project_memory() {
    let root = std::env::temp_dir().join(format!("waku-context-steer-{}", Uuid::new_v4()));
    let repo = root.join("repo");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::write(repo.join("src/lib.rs"), "pub fn entry() {}\n").unwrap();
    let memory_store = repo.join(".goddard/memory");
    std::fs::create_dir_all(&memory_store).unwrap();
    std::fs::write(memory_store.join("MEMORY.md"), "raw legacy note\n").unwrap();

    let store = StateStore::daemon(root.join("app.db"));
    let mut state = PersistedState::fresh(repo.clone());
    state.sessions[0].begin_turn("seed");
    state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
    let session_id = state.sessions[0].id;
    store.save(&mut state).unwrap();
    let backend = WakuBackend::new(
        DaemonSettingsStore::open(root.join("settings.json")).unwrap(),
        store,
    )
    .unwrap();
    backend.agent.note_surface(
        session_id,
        crate::agent::AgentSurfaceScope {
            task_tools: true,
            settings_writes: true,
            parent_task_id: None,
            boss: false,
            memory: true,
        },
    );

    // Seed the project bucket the way the session's own
    // `goddard-agent memory record` then `confirm` saves it.
    let proposed = backend
        .handle_boss_operation(
            Some(session_id),
            waku_protocol::boss::BossOperation::Memory {
                operation: waku_protocol::boss::MemoryOperation::Record {
                    bucket: None,
                    project: None,
                    kind: waku_protocol::boss::MemoryNoteKind::Fact,
                    text: "the release freeze lands on Fridays".into(),
                    retry_key: "freeze-1".into(),
                },
            },
            &EventSink::detached(),
        )
        .unwrap();

    confirm_memory_proposal(&backend, session_id, proposed);

    let capture = Arc::new(CaptureDriver::default());
    let driver = crate::driver::DriverHandle::from_control(capture.clone());
    backend.steer_first_prompt_context(session_id, "fix the bug", &driver, &EventSink::detached());

    let steers = capture.steers.lock().clone();
    assert_eq!(steers.len(), 1);
    let steer = &steers[0];
    assert!(steer.contains("<project-memory>"));
    assert!(steer.contains("`goddard-agent memory`"));
    assert!(steer.contains("the release freeze lands on Fridays"));
    assert!(!steer.contains("raw legacy note"));

    // The accepted carry settles it — the next prompt steers nothing.
    backend.agent.take_pending_steer(session_id, steer).unwrap();
    backend.agent.mark_surface_announced(session_id);
    backend.agent.mark_memory_delivered(session_id);
    backend.steer_first_prompt_context(session_id, "follow up", &driver, &EventSink::detached());
    assert_eq!(
        capture.steers.lock().len(),
        1,
        "project memory does not re-steer"
    );

    let _ = std::fs::remove_dir_all(&root);
}

/// The same operation surface gates by session: an ordinary task agent
/// reaches only its own project's shared bucket, while a session stamped
/// boss-managed or launched without a project resolves no default.
#[test]
fn task_agent_memory_ops_scope_to_the_task_project() {
    let root = std::env::temp_dir().join(format!("waku-memory-scope-{}", Uuid::new_v4()));
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let store = StateStore::daemon(root.join("app.db"));
    let mut state = PersistedState::fresh(repo.clone());
    state.sessions[0].begin_turn("seed");
    state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
    let session_id = state.sessions[0].id;
    store.save(&mut state).unwrap();
    let backend = WakuBackend::new(
        DaemonSettingsStore::open(root.join("settings.json")).unwrap(),
        store,
    )
    .unwrap();

    // The boss holds a named bucket the task agent must never see.
    let boss_id = Uuid::new_v4();
    backend.boss.set_session_id(boss_id).unwrap();
    let waku_protocol::boss::BossResult::Memory { buckets, .. } = backend
        .handle_boss_operation(
            Some(boss_id),
            waku_protocol::boss::BossOperation::Memory {
                operation: waku_protocol::boss::MemoryOperation::CreateBucket {
                    name: "Private".into(),
                    purpose: String::new(),
                },
            },
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("create returns the minted bucket")
    };
    let private_id = buckets[0]["id"].as_str().unwrap().to_owned();

    let memory = |operation| {
        backend.handle_boss_operation(
            Some(session_id),
            waku_protocol::boss::BossOperation::Memory { operation },
            &EventSink::detached(),
        )
    };
    use waku_protocol::boss::{BossResult, MemoryNoteKind, MemoryOperation};

    // Unqualified operations land on the task's project bucket.
    let BossResult::Memory {
        bucket: Some(echoed),
        proposal: Some(_),
        recorded: None,
        ..
    } = memory(MemoryOperation::Record {
        bucket: None,
        project: None,
        kind: MemoryNoteKind::Fact,
        text: "the formatter runs through `just fmt`".into(),
        retry_key: "task-note".into(),
    })
    .unwrap()
    else {
        panic!("the task agent writes to its project's shared bucket")
    };
    assert!(echoed.starts_with("project-"));

    // `buckets` and `overview` stay inside the grant.
    let BossResult::Memory { buckets, .. } = memory(MemoryOperation::ListBuckets).unwrap() else {
        panic!("buckets returns the visible set")
    };
    assert_eq!(buckets.len(), 1);
    assert_eq!(buckets[0]["id"], echoed);
    assert!(
        memory(MemoryOperation::Overview {
            bucket: None,
            project: None,
        })
        .is_ok()
    );

    // Named buckets stay boss-owned; `create` stays a boss operation.
    assert!(
        memory(MemoryOperation::Overview {
            bucket: Some(private_id),
            project: None,
        })
        .unwrap_err()
        .to_string()
        .contains("access denied")
    );
    assert!(
        memory(MemoryOperation::CreateBucket {
            name: "Nope".into(),
            purpose: String::new(),
        })
        .unwrap_err()
        .to_string()
        .contains("only the Boss")
    );

    // An incognito session resolves no project — no default bucket at all.
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == session_id)
            .unwrap();
        session.incognito = true;
    }
    assert!(
        memory(MemoryOperation::Overview {
            bucket: None,
            project: None,
        })
        .unwrap_err()
        .to_string()
        .contains("needs a bucket or a project")
    );

    let _ = std::fs::remove_dir_all(&root);
}

/// A successful `confirm` leaves a `memory_record` marker in the caller's
/// transcript, and a `Retract` naming that transcript settles the same
/// marker to its removed state while the note leaves the bucket.
#[test]
fn a_memory_record_posts_a_transcript_card_that_retract_settles() {
    let root = std::env::temp_dir().join(format!("waku-memory-card-{}", Uuid::new_v4()));
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let store = StateStore::daemon(root.join("app.db"));
    let mut state = PersistedState::fresh(repo.clone());
    state.sessions[0].begin_turn("seed");
    state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
    let session_id = state.sessions[0].id;
    store.save(&mut state).unwrap();
    let backend = WakuBackend::new(
        DaemonSettingsStore::open(root.join("settings.json")).unwrap(),
        store,
    )
    .unwrap();
    use waku_protocol::boss::{BossOperation, BossResult, MemoryNoteKind, MemoryOperation};

    let proposed = backend
        .handle_boss_operation(
            Some(session_id),
            BossOperation::Memory {
                operation: MemoryOperation::Record {
                    bucket: None,
                    project: None,
                    kind: MemoryNoteKind::Fact,
                    text: "the release freeze lands on Fridays".into(),
                    retry_key: "freeze-1".into(),
                },
            },
            &EventSink::detached(),
        )
        .unwrap();
    assert!(matches!(
        &proposed,
        BossResult::Memory {
            proposal: Some(_),
            recorded: None,
            ..
        }
    ));
    assert!(backend.boss.project_memory_digest(&repo).is_none());
    assert!(
        !backend
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|s| s.id == session_id)
            .unwrap()
            .transcript_blocks
            .iter()
            .flat_map(|b| &b.activities)
            .any(|a| a.tool_name.as_deref() == Some(waku_protocol::model::MEMORY_RECORD_TOOL_NAME))
    );
    let BossResult::Memory {
        recorded: Some(note),
        ..
    } = confirm_memory_proposal(&backend, session_id, proposed.clone())
    else {
        panic!("confirm returns the recorded note");
    };
    let note_id = note["id"].as_str().unwrap().to_owned();

    let marker_card = || {
        let state = backend.task_state.lock();
        let session = state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .unwrap();
        let markers: Vec<_> = session
            .transcript_blocks
            .iter()
            .flat_map(|block| &block.activities)
            .filter(|activity| {
                activity.tool_name.as_deref() == Some(waku_protocol::model::MEMORY_RECORD_TOOL_NAME)
            })
            .collect();
        assert_eq!(
            markers.len(),
            1,
            "confirmation posts exactly one memory card"
        );
        let marker = markers[0];
        waku_protocol::model::MemoryRecordCard::parse(marker.arguments.as_deref().unwrap())
            .expect("marker arguments carry the card")
    };
    let card = marker_card();
    assert_eq!(card.text, "the release freeze lands on Fridays");
    assert!(!card.retracted);
    confirm_memory_proposal(&backend, session_id, proposed.clone());
    assert!(!marker_card().retracted);

    backend
        .handle_boss_operation(
            Some(session_id),
            BossOperation::Memory {
                operation: MemoryOperation::Retract {
                    bucket: None,
                    project: None,
                    note_id: note_id.clone(),
                    session: Some(session_id),
                },
            },
            &EventSink::detached(),
        )
        .unwrap();

    // The persisted marker settles in place — the open transcript reads
    // removed without a reload — and the note is out of the bucket.
    assert!(marker_card().retracted);
    confirm_memory_proposal(&backend, session_id, proposed);
    assert!(
        marker_card().retracted,
        "a retry cannot undo the user's retraction"
    );
    let BossResult::Memory {
        feed: Some(feed), ..
    } = backend
        .handle_boss_operation(
            Some(session_id),
            BossOperation::Memory {
                operation: MemoryOperation::Feed,
            },
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("feed returns the records page")
    };
    assert!(feed["records"].as_array().unwrap().is_empty());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn boss_prompts_carry_the_header_and_a_pending_verdict_upgrades_to_the_digest() {
    let root = std::env::temp_dir().join(format!("waku-boss-header-{}", Uuid::new_v4()));
    let boss = crate::boss::BossService::open(root.join("boss")).unwrap();
    let boss_id = Uuid::new_v4();
    boss.set_session_id(boss_id).unwrap();

    let mut state = PersistedState::empty();
    let project = Project::from_path(root.join("app"));
    let mut task = AgentSession::new(project.id, ProviderKind::Claude);
    task.set_title("Fix login");
    task.status = SessionStatus::Working;
    // A stored row the daemon never hydrated: started, by definition.
    task.detail_loaded = false;
    state.projects.push(project);
    state.sessions.push(task);
    let task_state = Mutex::new(state);
    let automations = waku_protocol::automations::AutomationsState::default();

    // The first wrap spends the one-shot persona injection.
    let _ = wrap_boss_outbound_prompt(&task_state, &automations, &boss, boss_id, "prime".into());

    // Orientation and the current work brief ride every boss prompt — no
    // router verdict required. Only the digest needs a deferred verdict.
    let wrapped =
        wrap_boss_outbound_prompt(&task_state, &automations, &boss, boss_id, "hello".into());
    assert!(wrapped.contains("<goddard-boss-context>\nWork overview"));
    assert!(wrapped.contains("app: 1 task (1 active)"));
    assert!(!wrapped.contains("Fix login"));
    assert!(wrapped.ends_with("hello"));

    // A deferred attach upgrades the same block to the full digest —
    // once, then the header resumes.
    boss.router_defer_context(boss_id);
    let wrapped =
        wrap_boss_outbound_prompt(&task_state, &automations, &boss, boss_id, "hello".into());
    assert!(wrapped.contains("## app — "));
    assert!(wrapped.contains("\"Fix login\""));
    assert!(!wrapped.contains("Work overview"));
    let wrapped =
        wrap_boss_outbound_prompt(&task_state, &automations, &boss, boss_id, "hello".into());
    assert!(wrapped.contains("Work overview"));

    // Idle historical tasks alone no longer attach a context block.
    task_state.lock().sessions[0].status = SessionStatus::Idle;
    let wrapped =
        wrap_boss_outbound_prompt(&task_state, &automations, &boss, boss_id, "hello".into());
    assert!(!wrapped.contains("<goddard-boss-context>"));

    // Prompts to other sessions are never wrapped.
    let untouched = wrap_boss_outbound_prompt(
        &task_state,
        &automations,
        &boss,
        Uuid::new_v4(),
        "hi".into(),
    );
    assert_eq!(untouched, "hi");

    std::fs::remove_dir_all(root).ok();
}

/// A session plus its side chat in the test store; returns
/// (backend, session_id, side_chat_id). The default test settings keep
/// `agent_tools_enabled` off, so reads exercise the scoped exemption.
#[test]
#[ignore = "set GODDARD_TEST_AGENT_CLI to the built goddard-agent executable"]
fn memory_confirmation_through_the_built_cli_and_scoped_daemon_connection() {
    let root = std::env::temp_dir().join(format!("waku-memory-cli-{}", Uuid::new_v4()));
    let (backend, task, _) = read_scope_test_backend(&root);
    let mut settings = backend.settings.get();
    settings.agent_tools_enabled = true;
    backend.settings.replace(settings).unwrap();
    let token = backend.agent.mint(task);
    let backend = Arc::new(backend);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let server_shutdown = shutdown.clone();
    let server_backend = backend.clone();
    let server = std::thread::spawn(move || {
        crate::server::serve(
            listener,
            "test-desktop-token".into(),
            server_backend,
            server_shutdown,
            crate::server::ServerOptions::default(),
        )
        .unwrap()
    });
    struct Stop(Arc<std::sync::atomic::AtomicBool>);
    impl Drop for Stop {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::Release);
        }
    }
    let stop = Stop(shutdown);
    let run = |args: &[&str]| {
        let output =
            std::process::Command::new(std::env::var_os("GODDARD_TEST_AGENT_CLI").unwrap())
                .env("GODDARD_DAEMON_ADDRESS", address.to_string())
                .env("GODDARD_AGENT_TOKEN", &token)
                .env("GODDARD_TASK_ID", task.to_string())
                .args(args)
                .output()
                .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let note = r#"{"kind":"observation","text":"Dependency X checks its CRC only at EOF (reader audit, version Y).","retryKey":"cli-test"}"#;
    let text = run(&["memory", "record", "--json", note]);
    assert!(text.contains("Not saved to memory"));
    assert!(text.contains(waku_protocol::boss::MEMORY_RECORDING_GUIDANCE));
    assert!(
        backend
            .boss
            .project_memory_digest(&root.join("repo"))
            .is_none()
    );
    let proposed: Value = serde_json::from_str(&run(&[
        "memory", "record", "--json", note, "--output", "json",
    ]))
    .unwrap();
    assert!(proposed.get("recorded").is_none());
    assert!(
        proposed["proposal"]["review"]
            .as_str()
            .unwrap()
            .contains("Do not confirm automatically")
    );
    let id = proposed["proposal"]["id"].as_str().unwrap();
    assert!(text.contains(&format!("goddard-agent memory confirm {id}")));
    assert!(
        backend
            .boss
            .project_memory_digest(&root.join("repo"))
            .is_none()
    );
    let confirmed: Value =
        serde_json::from_str(&run(&["memory", "confirm", id, "--output", "json"])).unwrap();
    assert_eq!(confirmed["recorded"]["text"], proposed["proposal"]["text"]);
    assert!(
        backend
            .boss
            .project_memory_digest(&root.join("repo"))
            .unwrap()
            .contains("CRC")
    );
    drop(stop);
    server.join().unwrap();
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

fn read_scope_test_backend(root: &Path) -> (WakuBackend, Uuid, Uuid) {
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let store = StateStore::daemon(root.join("app.db"));
    let mut state = PersistedState::fresh(repo);
    state.sessions[0].begin_turn("seed");
    state.sessions[0].push_message(crate::model::MessageRole::Assistant, "seeded answer");
    state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
    let session_id = state.sessions[0].id;
    let mut side = crate::model::AgentSession::new(
        state.sessions[0].project_id,
        crate::model::ProviderKind::Codex,
    );
    side.side_chat_of = Some(session_id);
    side.begin_turn("side question");
    side.finish_active_turn(crate::model::TurnStatus::Completed);
    let side_id = side.id;
    state.sessions.push(side);
    store.save(&mut state).unwrap();
    let backend = WakuBackend::new(
        DaemonSettingsStore::open(root.join("settings.json")).unwrap(),
        store,
    )
    .unwrap();
    (backend, session_id, side_id)
}

#[cfg(unix)]
#[test]
fn computer_use_is_scoped_independently_of_task_and_settings_writes() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = std::env::temp_dir().join(format!("waku-cli-scope-{}", Uuid::new_v4()));
    let (backend, task, other) = read_scope_test_backend(&root);
    let repl = root.join("kernel");
    std::fs::write(
        &repl,
        include_str!("../../../waku-drivers/src/driver/fixtures/computer_use_kernel.py"),
    )
    .unwrap();
    std::fs::set_permissions(&repl, std::fs::Permissions::from_mode(0o700)).unwrap();
    let (events, _received) = crate::driver::test_event_channel();
    let service = crate::driver::bind_computer_use_for_test(
        task,
        repl,
        &root,
        events,
        backend.task_store.blobs(),
    );
    let mut settings = backend.settings.get();
    settings.agent_tools_enabled = false;
    settings.agent_settings_enabled = false;
    settings.computer_use_enabled = true;
    settings.computer_use_experiment_enabled = true;
    backend.settings.replace(settings.clone()).unwrap();
    backend.sessions.lock().insert(
        task,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(Arc::new(CaptureDriver::default())),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: true,
            provider: ProviderKind::Codex,
            cwd: root.join("repo"),
        },
    );
    assert!(matches!(
        backend
            .agent_computer_use(task, Some(task), Some("text"), None, None)
            .unwrap(),
        ResponsePayload::AgentComputerUseResult { .. }
    ));
    let run_request = waku_protocol::computer_use::ComputerUseRunRequest {
        url: "https://example.test".into(),
        goal: "Check the page".into(),
        values: Default::default(),
        verify: None,
        max_actions: None,
        timeout_ms: None,
    };
    assert!(
        backend
            .agent_computer_use_run(other, Some(task), run_request.clone())
            .unwrap_err()
            .to_string()
            .contains("cannot target another task")
    );
    assert!(
        backend
            .agent_computer_use(other, Some(task), Some("text"), None, None)
            .unwrap_err()
            .to_string()
            .contains("cannot target another task")
    );
    assert!(
        backend
            .agent_computer_use(other, Some(other), None, None, None)
            .unwrap_err()
            .to_string()
            .contains("unavailable")
    );
    assert!(backend.require_agent_tools().is_err());
    settings.computer_use_experiment_enabled = false;
    backend.settings.replace(settings).unwrap();
    assert!(
        backend
            .agent_computer_use(task, Some(task), None, None, None)
            .unwrap_err()
            .to_string()
            .contains("disabled")
    );
    let ResponsePayload::AgentComputerUseResult { result } = backend
        .agent_computer_use_run(task, Some(task), run_request)
        .unwrap()
    else {
        panic!("computer run must return its structured availability status");
    };
    assert_eq!(result["status"], "unavailable");
    assert_eq!(result["reason"], "computer_use_disabled");
    service.shutdown();
    drop(backend);
    remove_tree(root);
}

#[cfg(unix)]
#[test]
#[ignore = "set GODDARD_TEST_AGENT_CLI and GODDARD_TEST_JS_REPL to built executable paths"]
fn computer_use_through_the_built_cli_and_scoped_daemon_connection() {
    let root = std::env::temp_dir().join(format!("waku-cli-wire-{}", Uuid::new_v4()));
    let (backend, task, other) = read_scope_test_backend(&root);
    let (events, _received) = crate::driver::test_event_channel();
    let service = crate::driver::bind_computer_use_for_test(
        task,
        std::env::var_os("GODDARD_TEST_JS_REPL").unwrap().into(),
        &root,
        events,
        backend.task_store.blobs(),
    );
    let mut settings = backend.settings.get();
    settings.agent_tools_enabled = false;
    settings.agent_settings_enabled = false;
    settings.computer_use_enabled = true;
    settings.computer_use_experiment_enabled = true;
    backend.settings.replace(settings).unwrap();
    backend.sessions.lock().insert(
        task,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(Arc::new(CaptureDriver::default())),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: true,
            provider: ProviderKind::Codex,
            cwd: root.join("repo"),
        },
    );
    let token = backend.agent.mint(task);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let server_shutdown = shutdown.clone();
    let backend = Arc::new(backend);
    let server_backend = backend.clone();
    let server = std::thread::spawn(move || {
        crate::server::serve(
            listener,
            "test-desktop-token".into(),
            server_backend,
            server_shutdown,
            crate::server::ServerOptions::default(),
        )
        .unwrap()
    });
    struct Stop(Arc<std::sync::atomic::AtomicBool>);
    impl Drop for Stop {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::Release);
        }
    }
    let stop = Stop(shutdown);
    let run = |id: Uuid, args: &[&str], stdin: Option<&str>| {
        use std::io::Write as _;
        let mut child =
            std::process::Command::new(std::env::var_os("GODDARD_TEST_AGENT_CLI").unwrap())
                .env("GODDARD_DAEMON_ADDRESS", address.to_string())
                .env("GODDARD_AGENT_TOKEN", &token)
                .env("GODDARD_TASK_ID", id.to_string())
                .args(args)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
        if let Some(stdin) = stdin {
            child
                .stdin
                .as_mut()
                .unwrap()
                .write_all(stdin.as_bytes())
                .unwrap();
        }
        drop(child.stdin.take());
        child.wait_with_output().unwrap()
    };
    let first = run(
        task,
        &[
            "computer",
            "js",
            r#"{"code":"var persistent = 41; jsRepl.write(persistent);"}"#,
        ],
        None,
    );
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&first.stdout).unwrap()["content"][0]["text"],
        "41"
    );
    let next = run(
        task,
        &["computer", "js", "--stdin"],
        Some(r#"{"code":"jsRepl.write(++persistent);"}"#),
    );
    assert!(
        next.status.success(),
        "{}",
        String::from_utf8_lossy(&next.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&next.stdout).unwrap()["content"][0]["text"],
        "42"
    );
    let foreign = run(other, &["computer", "reset"], None);
    assert!(!foreign.status.success());
    assert!(String::from_utf8_lossy(&foreign.stderr).contains("cannot target another task"));
    let error = run(
        task,
        &[
            "computer",
            "js",
            r#"{"code":"throw new Error('expected CLI failure');"}"#,
        ],
        None,
    );
    assert!(!error.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&error.stdout).unwrap()["isError"],
        true
    );
    let image = run(
        task,
        &[
            "computer",
            "js",
            r#"{"code":"await jsRepl.emitImage('data:image/png;base64,aGVsbG8=');"}"#,
        ],
        None,
    );
    assert!(image.status.success());
    let result: Value = serde_json::from_slice(&image.stdout).unwrap();
    let image = result["content"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["type"] == "image")
        .unwrap();
    assert_eq!(
        std::fs::read(image["path"].as_str().unwrap()).unwrap(),
        b"hello"
    );
    assert!(run(task, &["computer", "reset"], None).status.success());
    let reset = run(
        task,
        &[
            "computer",
            "js",
            r#"{"code":"jsRepl.write(typeof persistent);"}"#,
        ],
        None,
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&reset.stdout).unwrap()["content"][0]["text"],
        "undefined"
    );
    // Neither unrelated feature becomes reachable merely because CUA works.
    assert!(
        !run(
            task,
            &[
                "prompt",
                r#"{"outcome_id":"00000000-0000-0000-0000-000000000001","prompt":"no"}"#
            ],
            None
        )
        .status
        .success()
    );
    assert!(
        !run(
            task,
            &["command", "upsert", r#"{"name":"no","script":"true"}"#],
            None
        )
        .status
        .success()
    );
    service.shutdown();
    drop(stop);
    server.join().unwrap();
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn agent_rename_consumes_own_task_grant_and_persists_title() {
    let root = std::env::temp_dir().join(format!("waku-agent-rename-{}", Uuid::new_v4()));
    let (backend, session_id, side_id) = read_scope_test_backend(&root);
    let events = EventSink::detached();
    assert!(
        backend
            .agent_rename_self(None, "No caller", &events)
            .is_err()
    );
    // No grant and no runtime to host the request card — refused
    // outright rather than parked where nobody can answer it.
    assert!(
        backend
            .agent_rename_self(Some(session_id), "Denied", &events)
            .is_err()
    );
    {
        let mut state = backend.task_state.lock();
        state.session_mut(session_id).unwrap().agent_rename_allowed = true;
        backend.task_store.save(&mut state).unwrap();
    }
    assert!(
        backend
            .agent_rename_self(Some(session_id), " ", &events)
            .is_err()
    );
    // Invalid input preserves approval, but even an unchanged valid title
    // uses it up. A second call must ask the user again.
    let current_title = backend
        .task_state
        .lock()
        .sessions
        .iter()
        .find(|session| session.id == session_id)
        .unwrap()
        .title
        .clone();
    let stale_grant = backend
        .task_state
        .lock()
        .session_mut(session_id)
        .unwrap()
        .clone();
    backend
        .agent_rename_self(Some(session_id), &current_title, &events)
        .unwrap();
    // A delayed client checkpoint must not restore the consumed grant,
    // even if its wall-clock timestamp is newer and the title was unchanged.
    for mut stale in [stale_grant.clone(), stale_grant.list_projection()] {
        stale.updated_at += 100;
        backend
            .handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id: Uuid::nil(),
                    runtime_id: Uuid::nil(),
                    command: Command::SaveTaskState {
                        projects: Vec::new(),
                        live_session_ids: vec![session_id],
                        sessions: vec![stale],
                        session_tails: Vec::new(),
                    },
                },
                EventSink::detached(),
                None,
            )
            .unwrap();
    }
    assert!(
        backend
            .agent_rename_self(Some(session_id), "Unapproved title", &events)
            .is_err()
    );
    {
        let mut state = backend.task_state.lock();
        state.session_mut(session_id).unwrap().agent_rename_allowed = true;
        backend.task_store.save(&mut state).unwrap();
    }
    backend
        .agent_rename_self(Some(session_id), "  My title  ", &events)
        .unwrap();
    assert!(
        backend
            .agent_rename_self(Some(session_id), "Another unapproved title", &events)
            .is_err()
    );
    let state = backend.task_state.lock();
    assert_eq!(
        state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .unwrap()
            .title,
        "My title"
    );
    assert_eq!(
        state
            .sessions
            .iter()
            .find(|session| session.id == side_id)
            .unwrap()
            .title,
        AgentSession::DEFAULT_TITLE
    );
    drop(state);
    let restored = StateStore::daemon(root.join("app.db")).load().unwrap();
    let own = restored
        .sessions
        .iter()
        .find(|session| session.id == session_id)
        .unwrap();
    assert_eq!(own.title, "My title");
    assert!(!own.agent_rename_allowed);
    let _ = std::fs::remove_dir_all(root);
}

/// Without a stored grant the rename parks a permission request on the
/// session; even a legacy "always" answer approves only that title.
/// A finished turn never drains the wait.
#[test]
fn an_ungranted_agent_rename_parks_a_request_until_answered() {
    let root = std::env::temp_dir().join(format!("waku-agent-rename-req-{}", Uuid::new_v4()));
    let (backend, session_id, _side_id) = read_scope_test_backend(&root);
    backend.sessions.lock().insert(
        session_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(Arc::new(CaptureDriver::default())),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.join("repo"),
        },
    );
    let events = EventSink::detached();
    for (title, option) in [("Fresh title", "always"), ("Next title", "once")] {
        let stale = backend
            .task_state
            .lock()
            .session_mut(session_id)
            .unwrap()
            .clone();
        std::thread::scope(|scope| {
            let rename =
                scope.spawn(|| backend.agent_rename_self(Some(session_id), title, &events));
            let request_id = loop {
                if let Some(request_id) = backend.agent.parked_permission_request(session_id) {
                    break request_id;
                }
                assert!(!rename.is_finished(), "each rename must wait for approval");
                std::thread::sleep(std::time::Duration::from_millis(5));
            };
            assert!(request_id.starts_with(waku_protocol::AGENT_RENAME_REQUEST_PREFIX));
            // A finished turn does not drain the request — the card outlives
            // the fold so it stays answerable.
            backend.agent.note_driver_event(
                session_id,
                &DriverEvent::TurnFinished {
                    success: true,
                    summary: None,
                    summary_i18n: None,
                },
            );
            assert!(
                backend
                    .agent
                    .parked_permission_request(session_id)
                    .is_some()
            );
            assert_eq!(
                backend.agent.resolve_permission(
                    session_id,
                    &Command::Respond {
                        request_id: request_id.clone(),
                        option_id: option.into(),
                    },
                ),
                Some(request_id)
            );
            assert!(matches!(rename.join().unwrap(), Ok(ResponsePayload::Ack)));
        });
        for mut checkpoint in [stale.clone(), stale.list_projection()] {
            checkpoint.updated_at += 100;
            backend
                .handle(
                    Request {
                        request_id: Uuid::new_v4(),
                        session_id: Uuid::nil(),
                        runtime_id: Uuid::nil(),
                        command: Command::SaveTaskState {
                            projects: Vec::new(),
                            live_session_ids: vec![session_id],
                            sessions: vec![checkpoint],
                            session_tails: Vec::new(),
                        },
                    },
                    EventSink::detached(),
                    None,
                )
                .unwrap();
            let mut state = backend.task_state.lock();
            let session = state.session_mut(session_id).unwrap();
            assert_eq!(session.title, title);
            assert!(!session.agent_rename_allowed);
        }
    }
    let state = backend.task_state.lock();
    let session = state
        .sessions
        .iter()
        .find(|session| session.id == session_id)
        .unwrap();
    assert_eq!(session.title, "Next title");
    assert!(!session.agent_rename_allowed);
    let _ = std::fs::remove_dir_all(root);
}

/// A declined request fails the call and leaves the title — and the
/// grant — untouched.
#[test]
fn a_declined_agent_rename_leaves_the_title_alone() {
    let root = std::env::temp_dir().join(format!("waku-agent-rename-deny-{}", Uuid::new_v4()));
    let (backend, session_id, _side_id) = read_scope_test_backend(&root);
    backend.sessions.lock().insert(
        session_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(Arc::new(CaptureDriver::default())),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.join("repo"),
        },
    );
    let events = EventSink::detached();
    std::thread::scope(|scope| {
        let rename = scope.spawn(|| backend.agent_rename_self(Some(session_id), "Nope", &events));
        let request_id = loop {
            if let Some(request_id) = backend.agent.parked_permission_request(session_id) {
                break request_id;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        backend.agent.resolve_permission(
            session_id,
            &Command::Respond {
                request_id,
                option_id: "deny".into(),
            },
        );
        assert!(rename.join().unwrap().is_err());
    });
    let state = backend.task_state.lock();
    let session = state
        .sessions
        .iter()
        .find(|session| session.id == session_id)
        .unwrap();
    assert_eq!(session.title, AgentSession::DEFAULT_TITLE);
    assert!(!session.agent_rename_allowed);
    let _ = std::fs::remove_dir_all(root);
}

/// A request the runtime underneath died for resolves unanswered — the
/// parked CLI call errors out instead of waiting on a card nobody can
/// answer.
#[test]
fn an_agent_rename_unparks_when_the_runtime_dies() {
    let root = std::env::temp_dir().join(format!("waku-agent-rename-drain-{}", Uuid::new_v4()));
    let (backend, session_id, _side_id) = read_scope_test_backend(&root);
    backend.sessions.lock().insert(
        session_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(Arc::new(CaptureDriver::default())),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.join("repo"),
        },
    );
    let events = EventSink::detached();
    std::thread::scope(|scope| {
        let rename =
            scope.spawn(|| backend.agent_rename_self(Some(session_id), "Too late", &events));
        loop {
            if backend
                .agent
                .parked_permission_request(session_id)
                .is_some()
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        backend
            .agent
            .note_driver_event(session_id, &DriverEvent::ProcessExited);
        assert!(rename.join().unwrap().is_err());
    });
    let state = backend.task_state.lock();
    let session = state
        .sessions
        .iter()
        .find(|session| session.id == session_id)
        .unwrap();
    assert_eq!(session.title, AgentSession::DEFAULT_TITLE);
    assert!(!session.agent_rename_allowed);
    let _ = std::fs::remove_dir_all(root);
}

/// Seeds a started sibling task (and its own side chat) plus a task in a
/// second project, beside `read_scope_test_backend`'s caller and side
/// chat. Returns `(sibling, sibling's side chat, foreign, archived)`.
fn archive_proposal_targets(backend: &WakuBackend, root: &Path) -> (Uuid, Uuid, Uuid, Uuid) {
    let mut state = backend.task_state.lock();
    let project_id = state.sessions[0].project_id;
    let started = |project_id| {
        let mut session = AgentSession::new(project_id, ProviderKind::Codex);
        session.begin_turn("seed");
        session.finish_active_turn(crate::model::TurnStatus::Completed);
        session
    };
    let target = started(project_id);
    let target_id = target.id;
    let mut target_side = started(project_id);
    target_side.side_chat_of = Some(target_id);
    let target_side_id = target_side.id;
    let foreign_project = Project::from_path(root.join("elsewhere"));
    let foreign = started(foreign_project.id);
    let foreign_id = foreign.id;
    let mut archived = started(project_id);
    archived.archived_at = Some(crate::model::unix_time());
    let archived_id = archived.id;
    state.projects.push(foreign_project);
    state.push_session(target);
    state.push_session(target_side);
    state.push_session(foreign);
    state.push_session(archived);
    drop(state);
    (target_id, target_side_id, foreign_id, archived_id)
}

/// Every refusal happens before a card parks: the gate, an empty or
/// unknown set, a foreign task, a side chat, an already-archived task,
/// and a caller with no runtime to host the request.
#[test]
fn an_archive_proposal_validates_before_parking() {
    let root = std::env::temp_dir().join(format!("waku-agent-archive-val-{}", Uuid::new_v4()));
    let (backend, session_id, side_id) = read_scope_test_backend(&root);
    let (target_id, _target_side_id, foreign_id, archived_id) =
        archive_proposal_targets(&backend, &root);
    let events = EventSink::detached();
    assert!(
        backend
            .agent_propose_archive(None, vec![target_id], None, &events)
            .is_err()
    );
    // The agent surface is off by default — the proposal is refused
    // before anything is even validated.
    assert!(
        backend
            .agent_propose_archive(Some(session_id), vec![target_id], None, &events)
            .is_err()
    );
    let mut settings = backend.settings.get();
    settings.agent_tools_enabled = true;
    backend.settings.replace(settings).unwrap();
    for ids in [
        vec![],
        vec![Uuid::new_v4()],
        vec![foreign_id],
        vec![side_id],
        vec![archived_id],
    ] {
        assert!(
            backend
                .agent_propose_archive(Some(session_id), ids, None, &events)
                .is_err()
        );
    }
    // A valid set still needs a running runtime to show the card on.
    assert!(
        backend
            .agent_propose_archive(
                Some(session_id),
                vec![target_id],
                Some("done".into()),
                &events,
            )
            .is_err()
    );
    assert!(
        backend
            .agent
            .parked_permission_request(session_id)
            .is_none()
    );
    let _ = std::fs::remove_dir_all(root);
}

/// An approved proposal archives the named tasks daemon-side — flag and
/// precedence bump — and deletes their side chats, the same shape a
/// client archive takes.
#[test]
fn an_approved_archive_proposal_archives_tasks_and_side_chats() {
    let root = std::env::temp_dir().join(format!("waku-agent-archive-{}", Uuid::new_v4()));
    let (backend, session_id, _side_id) = read_scope_test_backend(&root);
    let (target_id, target_side_id, _foreign_id, _archived_id) =
        archive_proposal_targets(&backend, &root);
    let mut settings = backend.settings.get();
    settings.agent_tools_enabled = true;
    backend.settings.replace(settings).unwrap();
    backend.sessions.lock().insert(
        session_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(Arc::new(CaptureDriver::default())),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.join("repo"),
        },
    );
    let events = EventSink::detached();
    std::thread::scope(|scope| {
        let proposal = scope.spawn(|| {
            backend.agent_propose_archive(
                Some(session_id),
                vec![target_id],
                Some("finished investigation".into()),
                &events,
            )
        });
        let request_id = loop {
            if let Some(request_id) = backend.agent.parked_permission_request(session_id) {
                break request_id;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert!(request_id.starts_with(waku_protocol::AGENT_ARCHIVE_REQUEST_PREFIX));
        // A finished turn does not drain the request — the card stays
        // answerable after the fold.
        backend.agent.note_driver_event(
            session_id,
            &DriverEvent::TurnFinished {
                success: true,
                summary: None,
                summary_i18n: None,
            },
        );
        assert!(
            backend
                .agent
                .parked_permission_request(session_id)
                .is_some()
        );
        backend.agent.resolve_permission(
            session_id,
            &Command::Respond {
                request_id,
                option_id: "archive".into(),
            },
        );
        assert!(matches!(proposal.join().unwrap(), Ok(ResponsePayload::Ack)));
    });
    let state = backend.task_state.lock();
    let target = state
        .sessions
        .iter()
        .find(|session| session.id == target_id)
        .unwrap();
    assert!(target.archived_at.is_some());
    assert!(
        state
            .sessions
            .iter()
            .all(|session| session.id != target_side_id)
    );
    assert!(
        state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .unwrap()
            .archived_at
            .is_none()
    );
    drop(state);
    let restored = StateStore::daemon(root.join("app.db")).load().unwrap();
    let stored = restored
        .sessions
        .iter()
        .find(|session| session.id == target_id)
        .unwrap();
    assert!(stored.archived_at.is_some());
    assert!(
        restored
            .sessions
            .iter()
            .all(|session| session.id != target_side_id)
    );
    let _ = std::fs::remove_dir_all(root);
}

/// A repeated answer for a settled request is a duplicate delivery: the
/// provider never minted the id, so the daemon consumes it rather than
/// forwarding it to a driver that has nothing parked under it. The second
/// approval settles harmlessly and archives nothing twice.
#[test]
fn a_duplicate_archive_answer_is_consumed() {
    let root = std::env::temp_dir().join(format!("waku-agent-archive-dup-{}", Uuid::new_v4()));
    let (backend, session_id, _side_id) = read_scope_test_backend(&root);
    let (target_id, _target_side_id, _foreign_id, _archived_id) =
        archive_proposal_targets(&backend, &root);
    let mut settings = backend.settings.get();
    settings.agent_tools_enabled = true;
    backend.settings.replace(settings).unwrap();
    backend.sessions.lock().insert(
        session_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(Arc::new(CaptureDriver::default())),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.join("repo"),
        },
    );
    let events = EventSink::detached();
    std::thread::scope(|scope| {
        let proposal = scope.spawn(|| {
            backend.agent_propose_archive(Some(session_id), vec![target_id], None, &events)
        });
        let request_id = loop {
            if let Some(request_id) = backend.agent.parked_permission_request(session_id) {
                break request_id;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        let respond = || Command::Respond {
            request_id: request_id.clone(),
            option_id: "archive".into(),
        };
        // The first answer resolves the parked request and archives.
        assert_eq!(
            backend.agent.resolve_permission(session_id, &respond()),
            Some(request_id.clone())
        );
        assert!(matches!(proposal.join().unwrap(), Ok(ResponsePayload::Ack)));
        // A second delivery of the same answer is consumed — settled,
        // never forwarded — and no archive runs again.
        assert_eq!(
            backend.agent.resolve_permission(session_id, &respond()),
            Some(request_id)
        );
        assert!(
            backend
                .agent
                .parked_permission_request(session_id)
                .is_none()
        );
    });
    let state = backend.task_state.lock();
    assert!(
        state
            .sessions
            .iter()
            .find(|session| session.id == target_id)
            .unwrap()
            .archived_at
            .is_some()
    );
    drop(state);
    let _ = std::fs::remove_dir_all(root);
}

/// A target the user archived or removed while its card waited cannot take
/// the approval — the proposal fails naming it rather than reporting a
/// silent skip — while every still-archivable target archives.
#[test]
fn an_approved_archive_proposal_reports_stale_targets() {
    let root = std::env::temp_dir().join(format!("waku-agent-archive-stale-{}", Uuid::new_v4()));
    let (backend, session_id, _side_id) = read_scope_test_backend(&root);
    let (stale_id, _target_side_id, _foreign_id, _archived_id) =
        archive_proposal_targets(&backend, &root);
    let (gone_id, live_id) = {
        let mut state = backend.task_state.lock();
        let project_id = state
            .sessions
            .iter()
            .find(|session| session.id == stale_id)
            .unwrap()
            .project_id;
        let started = |title: &str| {
            let mut session = AgentSession::new(project_id, ProviderKind::Codex);
            session.title = title.to_owned();
            session.begin_turn("seed");
            session.finish_active_turn(crate::model::TurnStatus::Completed);
            session
        };
        let gone = started("Gone");
        let live = started("Live");
        let ids = (gone.id, live.id);
        state.push_session(gone);
        state.push_session(live);
        drop(state);
        ids
    };
    let mut settings = backend.settings.get();
    settings.agent_tools_enabled = true;
    backend.settings.replace(settings).unwrap();
    backend.sessions.lock().insert(
        session_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(Arc::new(CaptureDriver::default())),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.join("repo"),
        },
    );
    let events = EventSink::detached();
    std::thread::scope(|scope| {
        let proposal = scope.spawn(|| {
            backend.agent_propose_archive(
                Some(session_id),
                vec![stale_id, gone_id, live_id],
                None,
                &events,
            )
        });
        let request_id = loop {
            if let Some(request_id) = backend.agent.parked_permission_request(session_id) {
                break request_id;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        // One target archives and one disappears while the card waits —
        // both go stale before the approval lands.
        backend.archive_sessions(&[stale_id]).unwrap();
        backend
            .task_state
            .lock()
            .sessions
            .retain(|session| session.id != gone_id);
        backend.agent.resolve_permission(
            session_id,
            &Command::Respond {
                request_id,
                option_id: "archive".into(),
            },
        );
        let error = proposal.join().unwrap().unwrap_err();
        let text = format!("{error:#}");
        assert!(text.contains("was already archived"), "error: {text}");
        assert!(text.contains("no longer exists"), "error: {text}");
    });
    // The live target still archived — the failure names what missed,
    // it does not roll back what took.
    let state = backend.task_state.lock();
    for id in [stale_id, live_id] {
        assert!(
            state
                .sessions
                .iter()
                .find(|session| session.id == id)
                .unwrap()
                .archived_at
                .is_some()
        );
    }
    assert!(state.sessions.iter().all(|session| session.id != gone_id));
    drop(state);
    let _ = std::fs::remove_dir_all(root);
}

/// A declined proposal fails the call and leaves every task untouched.
#[test]
fn a_declined_archive_proposal_archives_nothing() {
    let root = std::env::temp_dir().join(format!("waku-agent-archive-deny-{}", Uuid::new_v4()));
    let (backend, session_id, _side_id) = read_scope_test_backend(&root);
    let (target_id, _target_side_id, _foreign_id, _archived_id) =
        archive_proposal_targets(&backend, &root);
    let mut settings = backend.settings.get();
    settings.agent_tools_enabled = true;
    backend.settings.replace(settings).unwrap();
    backend.sessions.lock().insert(
        session_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(Arc::new(CaptureDriver::default())),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.join("repo"),
        },
    );
    let events = EventSink::detached();
    std::thread::scope(|scope| {
        let proposal = scope.spawn(|| {
            backend.agent_propose_archive(Some(session_id), vec![target_id], None, &events)
        });
        let request_id = loop {
            if let Some(request_id) = backend.agent.parked_permission_request(session_id) {
                break request_id;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        backend.agent.resolve_permission(
            session_id,
            &Command::Respond {
                request_id,
                option_id: "deny".into(),
            },
        );
        assert!(proposal.join().unwrap().is_err());
    });
    let state = backend.task_state.lock();
    assert!(
        state
            .sessions
            .iter()
            .find(|session| session.id == target_id)
            .unwrap()
            .archived_at
            .is_none()
    );
    let _ = std::fs::remove_dir_all(root);
}

/// The boss principal's reach is the one `search` already grants: its own
/// project holds only its session, so a proposal may name a task in any
/// project the daemon knows. It is still only a proposal — the card parks
/// on the boss chat naming the task's project, and nothing archives until
/// the user approves.
#[test]
fn a_boss_archive_proposal_reaches_other_projects() {
    let root = std::env::temp_dir().join(format!("waku-boss-archive-{}", Uuid::new_v4()));
    let (backend, boss_id, _side_id) = read_scope_test_backend(&root);
    backend.boss.set_session_id(boss_id).unwrap();
    let (_target_id, target_side_id, foreign_id, archived_id) =
        archive_proposal_targets(&backend, &root);
    let mut settings = backend.settings.get();
    settings.agent_tools_enabled = true;
    backend.settings.replace(settings).unwrap();
    let boss_runtime = Uuid::new_v4();
    backend.sessions.lock().insert(
        boss_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: boss_runtime,
            driver: DriverHandle::from_control(Arc::new(CaptureDriver::default())),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.join("repo"),
        },
    );
    // The hub only emits to runtimes it knows — register the boss's so the
    // tap sees the parked card like an attached client would.
    let events = EventSink::detached().begin_session_runtime(boss_id, boss_runtime);
    let tapped = events.tapped_events();
    // The wider reach changes no other rule: unknown ids, side chats, and
    // already-archived tasks still fail before a card parks.
    for ids in [
        vec![Uuid::new_v4()],
        vec![target_side_id],
        vec![archived_id],
    ] {
        assert!(
            backend
                .agent_propose_archive(Some(boss_id), ids, None, &events)
                .is_err()
        );
    }
    assert!(backend.agent.parked_permission_request(boss_id).is_none());
    std::thread::scope(|scope| {
        let proposal = scope.spawn(|| {
            backend.agent_propose_archive(
                Some(boss_id),
                vec![foreign_id],
                Some("project shipped".into()),
                &events,
            )
        });
        let mut request_id = None;
        while request_id.is_none() && !proposal.is_finished() {
            request_id = backend.agent.parked_permission_request(boss_id);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let request_id = request_id.unwrap_or_default();
        // The card lands on the boss chat and names the task's own
        // project — the approver can see which project's task is named.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut card = None;
        while card.is_none() && std::time::Instant::now() < deadline {
            match tapped.try_recv() {
                Ok(crate::ServerMessage::Event(event)) if event.event.kind == "permission" => {
                    card = Some(event);
                }
                Ok(_) => {}
                Err(crossbeam_channel::TryRecvError::Empty) => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
        let archived_while_parked = backend
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|session| session.id == foreign_id)
            .unwrap()
            .archived_at
            .is_some();
        backend.agent.resolve_permission(
            boss_id,
            &Command::Respond {
                request_id: request_id.clone(),
                option_id: "archive".into(),
            },
        );
        let outcome = proposal.join().unwrap();
        // Every check lands after the proposal thread joined — a failure
        // reports instead of stranding the parked call.
        assert!(request_id.starts_with(waku_protocol::AGENT_ARCHIVE_REQUEST_PREFIX));
        let card = card.expect("the permission card reached the boss chat");
        assert_eq!(card.session_id, boss_id);
        let detail = card.event.payload["detail"].as_str().unwrap_or_default();
        assert!(detail.contains("(elsewhere)"), "card detail: {detail}");
        assert!(detail.contains("project shipped"), "card detail: {detail}");
        // Nothing archived while the card waited on the user.
        assert!(!archived_while_parked);
        assert!(matches!(outcome, Ok(ResponsePayload::Ack)));
    });
    let state = backend.task_state.lock();
    assert!(
        state
            .sessions
            .iter()
            .find(|session| session.id == foreign_id)
            .unwrap()
            .archived_at
            .is_some()
    );
    assert!(
        state
            .sessions
            .iter()
            .find(|session| session.id == boss_id)
            .unwrap()
            .archived_at
            .is_none()
    );
    drop(state);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_scoped_read_reaches_self_and_a_side_chats_parent() {
    let root = std::env::temp_dir().join(format!("waku-read-scope-{}", Uuid::new_v4()));
    let (backend, session_id, side_id) = read_scope_test_backend(&root);

    // Self-read works with the task-tools flag off, addressed or bare.
    for (outcome_id, thread_id) in [(Some(session_id), None), (None, None)] {
        let read = backend
            .agent_read_session(Some(session_id), outcome_id, thread_id, None, None)
            .expect("a self read is always in scope");
        let ResponsePayload::AgentSessionTranscript { transcript } = read else {
            panic!("expected a transcript");
        };
        assert_eq!(transcript.task_id, session_id);
        assert_eq!(transcript.items.len(), 2);
    }

    // The side chat reads its parent; the reverse direction is not in
    // scope while the flag is off.
    assert!(
        backend
            .agent_read_session(Some(side_id), Some(session_id), None, None, None)
            .is_ok()
    );
    assert!(
        backend
            .agent_read_session(Some(session_id), Some(side_id), None, None, None)
            .is_err()
    );
    // A credential cannot read an unrelated task either.
    assert!(
        backend
            .agent_read_session(Some(session_id), Some(Uuid::new_v4()), None, None, None)
            .is_err()
    );

    // A turn filter returns that turn's entries; a missing turn is a
    // clean error, not an empty transcript.
    let read = backend
        .agent_read_session(Some(session_id), None, None, None, Some(1))
        .expect("turn 1 exists");
    let ResponsePayload::AgentSessionTranscript { transcript } = read else {
        panic!("expected a transcript");
    };
    assert_eq!(transcript.items.len(), 2);
    assert!(transcript.items.iter().all(|item| item.turn == Some(1)));
    let error = backend
        .agent_read_session(Some(session_id), None, None, None, Some(9))
        .unwrap_err();
    assert!(error.to_string().contains("has no turn 9"));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn resolve_agent_target_reads_cursors_off_the_state_lock() {
    let root = std::env::temp_dir().join(format!("waku-resolve-{}", Uuid::new_v4()));
    let (backend, session_id, _side_id) = read_scope_test_backend(&root);
    {
        let mut state = backend.task_state.lock();
        let session = state.session_mut(session_id).unwrap();
        // The cursor is detail, so it must land while the session is
        // loaded — a skeleton save would write list columns only.
        backend.task_store.hydrate(session).unwrap();
        session.provider_cursor = Some(crate::model::ProviderResumeCursor::Codex {
            thread_id: "thread-1".to_owned(),
        });
        backend.task_store.save(&mut state).unwrap();
    }
    // Evict the resident detail so the resolver has to read the cursor
    // back from the store — the read used to run under the global lock.
    {
        let mut state = backend.task_state.lock();
        let session = state.session_mut(session_id).unwrap();
        *session = session.list_projection();
        assert!(!session.detail_loaded);
    }
    let resolved = backend
        .resolve_agent_target(
            None,
            Some("thread-1".to_owned()),
            Some(crate::model::ProviderKind::Codex),
        )
        .unwrap();
    assert_eq!(resolved, session_id);
    {
        let state = backend.task_state.lock();
        let session = state.sessions.iter().find(|s| s.id == session_id).unwrap();
        assert!(session.detail_loaded);
    }
    assert!(
        backend
            .resolve_agent_target(None, Some("no-such-thread".to_owned()), None)
            .is_err()
    );
    let _ = std::fs::remove_dir_all(&root);
}

pub(crate) fn surface_test_backend(root: &Path) -> (WakuBackend, Uuid) {
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let store = StateStore::daemon(root.join("app.db"));
    let mut state = PersistedState::fresh(repo);
    state.sessions[0].begin_turn("seed");
    state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
    let session_id = state.sessions[0].id;
    store.save(&mut state).unwrap();
    let mut backend = WakuBackend::new(
        DaemonSettingsStore::open(root.join("settings.json")).unwrap(),
        store,
    )
    .unwrap();
    // Existing file-failure fixtures explicitly exercise the standalone JSON host.
    // Enabled daemon startup and activation use SQLite and have separate coverage.
    if !backend.settings.get().boss_experiment_enabled {
        backend.boss = Arc::new(crate::boss::BossService::disabled(root.join("boss")));
    }
    backend.agent.note_surface(
        session_id,
        crate::agent::AgentSurfaceScope {
            task_tools: true,
            settings_writes: true,
            parent_task_id: None,
            boss: false,
            memory: true,
        },
    );
    (backend, session_id)
}

#[test]
fn the_agent_surface_instruction_rides_the_context_steer_once() {
    let root = std::env::temp_dir().join(format!("waku-context-steer-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let capture = Arc::new(CaptureDriver::default());
    let driver = crate::driver::DriverHandle::from_control(capture.clone());

    backend.steer_first_prompt_context(
        session_id,
        "create a task for this",
        &driver,
        &EventSink::detached(),
    );

    let steers = capture.steers.lock().clone();
    assert_eq!(steers.len(), 1);
    assert!(steers[0].contains("`goddard-agent`"));
    assert!(steers[0].contains("create, start, or spawn"));
    assert!(steers[0].contains("`map` — request Jev-ranked source context"));
    assert!(steers[0].contains("<project-memory>"));

    // The accepted echo marks the surface delivered; the next prompt
    // owes no block, so nothing steers at all.
    assert!(
        backend
            .agent
            .take_pending_steer(session_id, &steers[0])
            .is_some()
    );
    backend.agent.mark_surface_announced(session_id);
    backend.agent.mark_memory_delivered(session_id);
    backend.steer_first_prompt_context(session_id, "follow up", &driver, &EventSink::detached());
    assert_eq!(capture.steers.lock().len(), 1, "nothing re-injects");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_side_chats_parent_index_rides_the_context_steer_once() {
    let root = std::env::temp_dir().join(format!("waku-context-steer-{}", Uuid::new_v4()));
    let (backend, session_id, side_id) = read_scope_test_backend(&root);
    // The launch minted the side chat's env — the index names the read
    // surface the credential actually carries.
    backend.agent.note_surface(
        side_id,
        crate::agent::AgentSurfaceScope {
            task_tools: false,
            settings_writes: false,
            parent_task_id: Some(session_id),
            boss: false,
            memory: true,
        },
    );
    let capture = Arc::new(CaptureDriver::default());
    let driver = crate::driver::DriverHandle::from_control(capture.clone());

    backend.steer_first_prompt_context(side_id, "side question", &driver, &EventSink::detached());

    let steers = capture.steers.lock().clone();
    assert_eq!(steers.len(), 1);
    let steer = &steers[0];
    assert!(steer.contains("kind=\"index\""));
    // The parent's user text verbatim, its reply as a cue line, and the
    // read invocations pointed at the parent's task id.
    assert!(steer.contains("User: seed"));
    assert!(steer.contains("— Assistant: seeded answer"));
    assert!(steer.contains(&format!("goddard-agent read {session_id}")));
    assert!(steer.contains("--turn N"));

    // An accepted carry settles the index — the next prompt's steer adds
    // nothing once every other block has also delivered.
    backend.agent.take_pending_steer(side_id, steer).unwrap();
    backend.agent.mark_parent_index_delivered(side_id);
    backend.agent.mark_memory_delivered(side_id);
    backend.agent.mark_surface_announced(side_id);
    backend.steer_first_prompt_context(side_id, "follow up", &driver, &EventSink::detached());
    assert_eq!(
        capture.steers.lock().len(),
        1,
        "the index does not re-steer"
    );

    // A session with no parent owes no index at all.
    assert!(backend.side_chat_parent_block(session_id).is_none());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_parent_index_without_the_cli_names_no_read_surface() {
    let root = std::env::temp_dir().join(format!("waku-context-steer-{}", Uuid::new_v4()));
    let (backend, _session_id, side_id) = read_scope_test_backend(&root);
    // No surface was noted — a daemon that never minted the env — so the
    // index is plain context, not a pointer to a missing command.
    let block = backend.side_chat_parent_block(side_id).unwrap();
    assert!(block.contains("kind=\"index\""));
    assert!(block.contains("User: seed"));
    assert!(!block.contains("goddard-agent read"));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_natively_announced_surface_stays_out_of_the_context_steer() {
    let root = std::env::temp_dir().join(format!("waku-context-steer-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let capture = Arc::new(CaptureDriver {
        surface_delivery: crate::driver::AgentSurfaceDelivery::Announced,
        ..Default::default()
    });
    let driver = crate::driver::DriverHandle::from_control(capture.clone());

    backend.steer_first_prompt_context(
        session_id,
        "create a task for this",
        &driver,
        &EventSink::detached(),
    );

    // The driver already told the session — the surface instruction is
    // absent; only the still-owed project-memory block steers.
    let steers = capture.steers.lock().clone();
    assert_eq!(steers.len(), 1);
    assert!(steers[0].contains("<project-memory>"));
    assert!(!steers[0].contains("create, start, or spawn"));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_agent_surface_prepends_once_for_non_steer_drivers() {
    let root = std::env::temp_dir().join(format!("waku-context-steer-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let capture = Arc::new(CaptureDriver::default());
    let driver = crate::driver::DriverHandle::from_control(capture.clone());

    let prompt = backend.prepend_agent_surface(session_id, &driver, "create a task".to_owned());
    assert!(prompt.starts_with("<goddard-agent>"));
    assert!(prompt.ends_with("create a task"));

    let prompt = backend.prepend_agent_surface(session_id, &driver, "next".to_owned());
    assert_eq!(prompt, "next");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_rejected_context_steer_leaves_the_session_eligible() {
    let root = std::env::temp_dir().join(format!("waku-context-steer-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let capture = Arc::new(CaptureDriver::default());
    let driver = crate::driver::DriverHandle::from_control(capture.clone());
    backend.steer_first_prompt_context(session_id, "first task", &driver, &EventSink::detached());
    assert_eq!(capture.steers.lock().len(), 1);

    // The steer missed the turn: the pending record drops but the
    // surface flag stays unset, so the next prompt injects again.
    let rejected = backend.agent.note_driver_event(
        session_id,
        &DriverEvent::SteerRejected {
            submission_id: None,
            message: capture.steers.lock()[0].clone(),
            reason: "turn ended".into(),
            reason_i18n: None,
            hidden: false,
        },
    );
    assert!(rejected.is_some_and(|steer| steer.context.is_some()));
    assert!(!backend.agent.context_steer_pending(session_id));

    backend.steer_first_prompt_context(session_id, "next task", &driver, &EventSink::detached());
    assert_eq!(
        capture.steers.lock().len(),
        2,
        "the next prompt retries the context steer"
    );

    let _ = std::fs::remove_dir_all(&root);
}

/// A driver that answers nothing; the forwarder only reaches for it
/// while draining a queued prompt, which these tests never do.
struct IdleDriver;

impl driver::DriverControl for IdleDriver {
    fn prompt(&self, _prompt: String) {}
    fn cancel(&self) {}
    fn respond(&self, _request_id: String, _option_id: String) {}
    fn rollback(&self, _turns: usize) -> anyhow::Result<Option<ProviderResumeCursor>> {
        Ok(None)
    }
}

#[test]
fn an_exited_runtime_releases_its_replay_journal() {
    let root = std::env::temp_dir().join(format!("waku-exit-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let session_id = Uuid::new_v4();
    let runtime_id = Uuid::new_v4();
    // The sink a runtime-starting request carries: bound to the session
    // and registered with the hub so emitted events journal.
    let events = EventSink::detached().begin_session_runtime(session_id, runtime_id);
    let (wake, _wakes) = smol::channel::bounded(1);
    let (driver_events, event_receiver) = driver::event_channel(wake);
    let driver = DriverHandle::from_control(Arc::new(IdleDriver));
    let sessions = Arc::new(Mutex::new(HashMap::from([(
        session_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id,
            driver: driver.clone(),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: true,
            computer_use_available: false,
            provider: ProviderKind::Claude,
            cwd: PathBuf::new(),
        },
    )])));
    driver_events
        .send(DriverEvent::TextDelta("streamed".into()))
        .unwrap();
    driver_events.send(DriverEvent::ProcessExited).unwrap();

    let task_state = Arc::new(Mutex::new(PersistedState::empty()));
    let task_store = Arc::new(StateStore::daemon(root.join("app.db")));
    forward_driver_events(
        session_id,
        runtime_id,
        event_receiver,
        events.clone(),
        driver,
        Arc::new(crate::agent::AgentState::default()),
        task_state.clone(),
        task_store.clone(),
        sessions.clone(),
        Arc::new(RuntimeLifecycles::default()),
        Arc::new(AutomationService::open(root.join("automations.json")).unwrap()),
        Arc::new(crate::boss::BossService::open(root.join("boss")).unwrap()),
        Arc::new(AutoPromptService::open(root.join("auto-prompts.json")).unwrap()),
        Arc::new((Mutex::new(RepoMaps::default()), Condvar::new())),
        root.clone(),
    );

    assert!(sessions.lock().is_empty());
    assert_eq!(events.journaled_event_count(session_id), 0);
    std::fs::remove_dir_all(&root).ok();
}

/// A replaced employee's buffered events belong to its retired runtime,
/// never to the replacement's credential, prompt queue, cursor or transcript.
#[test]
fn stale_runtime_events_preserve_the_replacement() {
    runtime_generation_stale_events(true);
}

#[test]
fn runtime_generation_ordinary_stale_events_preserve_the_replacement() {
    runtime_generation_stale_events(false);
}

fn runtime_generation_stale_events(managed: bool) {
    let root = std::env::temp_dir().join(format!("waku-stale-runtime-{}", Uuid::new_v4()));
    let (mut backend, _, session_id, _, capture) = employee_finish_fixture(&root);
    if !managed {
        backend.boss =
            Arc::new(crate::boss::BossService::open(root.join("ordinary-boss")).unwrap());
    }
    let last_active = backend.sessions.lock()[&session_id].last_active;
    let runtime_id = backend.sessions.lock()[&session_id].runtime_id;
    let old_runtime_id = Uuid::new_v4();
    let events = EventSink::detached().begin_session_runtime(session_id, old_runtime_id);
    events
        .send(WireDriverEvent::new("old-runtime", Value::Null))
        .unwrap();
    let replacement_events = events.begin_session_runtime(session_id, runtime_id);
    replacement_events
        .send(WireDriverEvent::new("replacement", Value::Null))
        .unwrap();
    let token = backend.agent.mint(session_id);
    backend.agent.expect_daemon_interrupt(session_id);
    for prompt in ["pending acceptance", "pending rejection"] {
        backend
            .agent
            .record_pending_steer(session_id, runtime_generation_prompt(prompt));
    }
    backend
        .agent
        .note_driver_event(session_id, &DriverEvent::TurnStarted);
    backend.agent.enqueue(
        session_id,
        crate::agent::AgentPrompt {
            prompt: "replacement follow-up".into(),
            transport: None,
            sender: None,
            queued_id: Some(Uuid::new_v4()),
            submission_id: None,
            context: None,
            hidden: false,
            report_trigger: None,
        },
    );
    backend
        .repo_maps
        .0
        .lock()
        .sessions
        .insert(session_id, root.clone());
    // A live automation run belongs to the replacement too; an old settle
    // must neither complete it nor mark it failed.
    let replacement_turn = {
        let mut state = backend.task_state.lock();
        let session = state.session_mut(session_id).unwrap();
        backend.task_store.hydrate(session).unwrap();
        session.begin_turn("replacement active turn");
        let turn = session.active_turn_id().unwrap();
        state.mark_session_dirty(session_id);
        backend.task_store.save(&mut state).unwrap();
        turn
    };
    let automation_path = root.join("replacement-automation.json");
    backend.automations = Arc::new(AutomationService::open(automation_path).unwrap());
    backend
        .automations
        .accept_test_runs(
            serde_json::from_value(serde_json::json!([{
                "id": Uuid::new_v4(), "automationId": Uuid::new_v4(),
                "trigger": "manual", "status": "running", "scheduledFor": 1,
                "sessionId": session_id, "turnId": replacement_turn,
                "messageId": Uuid::new_v4(), "createdAt": 1, "updatedAt": 1
            }]))
            .unwrap(),
        )
        .unwrap();
    let automation_before = backend.automations.document();
    assert_eq!(automation_before.runs.len(), 1);
    let before = serde_json::to_value(&backend.task_state.lock().sessions).unwrap();
    let employee_before = serde_json::to_value(backend.boss.employee(session_id)).unwrap();
    let (sender, receiver) = driver::test_event_channel();
    for event in [
        DriverEvent::Connected {
            provider_cursor: Some(ProviderResumeCursor::Codex {
                thread_id: "stale-thread".into(),
            }),
        },
        DriverEvent::TurnStarted,
        DriverEvent::TextDelta("stale answer".into()),
        DriverEvent::SteerAccepted {
            submission_id: None,
            message: "pending acceptance".into(),
            sent_by_task: None,
            hidden: false,
            report_trigger: None,
        },
        DriverEvent::SteerRejected {
            submission_id: None,
            message: "pending rejection".into(),
            reason: "stale".into(),
            reason_i18n: None,
            hidden: false,
        },
        DriverEvent::TurnFinished {
            success: true,
            summary: None,
            summary_i18n: None,
        },
        DriverEvent::ProcessExited,
    ] {
        sender.send(event).unwrap();
    }
    forward_driver_events(
        session_id,
        old_runtime_id,
        receiver,
        events.clone(),
        DriverHandle::from_control(capture),
        backend.agent.clone(),
        backend.task_state.clone(),
        backend.task_store.clone(),
        backend.sessions.clone(),
        backend.runtime_lifecycles.clone(),
        backend.automations.clone(),
        backend.boss.clone(),
        backend.auto_prompts.clone(),
        backend.repo_maps.clone(),
        backend.data_dir.clone(),
    );
    assert_eq!(backend.agent.resolve(&token), Some(session_id));
    assert_eq!(
        backend.sessions.lock()[&session_id].last_active,
        last_active
    );
    assert!(backend.agent.take_daemon_interrupt(session_id));
    for prompt in ["pending acceptance", "pending rejection"] {
        assert!(
            backend
                .agent
                .take_pending_steer(session_id, prompt)
                .is_some()
        );
    }
    assert!(backend.agent.has_queued(session_id));
    assert!(backend.agent.has_open_turn(session_id));
    assert_eq!(backend.sessions.lock()[&session_id].runtime_id, runtime_id);
    assert_eq!(backend.repo_maps.0.lock().sessions[&session_id], root);
    assert_eq!(
        serde_json::to_value(&backend.task_state.lock().sessions).unwrap(),
        before
    );
    assert_eq!(
        serde_json::to_value(backend.boss.employee(session_id)).unwrap(),
        employee_before
    );
    assert_eq!(backend.automations.document(), automation_before);
    assert_eq!(events.journaled_event_count(session_id), 1);
    std::fs::remove_dir_all(root).ok();
}

/// A provider may emit its entire lifetime before launch returns. Register
/// before forwarding so its cursor is recorded and its exit retires the entry.
fn runtime_generation_prompt(prompt: &str) -> crate::agent::AgentPrompt {
    crate::agent::AgentPrompt {
        prompt: prompt.into(),
        transport: None,
        sender: None,
        queued_id: Some(Uuid::new_v4()),
        submission_id: None,
        context: None,
        hidden: false,
        report_trigger: None,
    }
}

fn runtime_generation_entry(
    runtime_id: Uuid,
    capture: Arc<CaptureDriver>,
    cwd: &Path,
) -> RuntimeEntry {
    RuntimeEntry {
        mode: Default::default(),
        _admission: None,
        plan_gate: None,
        runtime_id,
        driver: DriverHandle::from_control(capture),
        stable: None,
        last_active: std::time::Instant::now(),
        resumable: true,
        computer_use_available: false,
        provider: ProviderKind::Codex,
        cwd: cwd.into(),
    }
}

fn runtime_generation_forward(
    backend: &WakuBackend,
    session_id: Uuid,
    runtime_id: Uuid,
    receiver: crossbeam_channel::Receiver<DriverEvent>,
    events: EventSink,
    driver: DriverHandle,
) {
    forward_driver_events(
        session_id,
        runtime_id,
        receiver,
        events,
        driver,
        backend.agent.clone(),
        backend.task_state.clone(),
        backend.task_store.clone(),
        backend.sessions.clone(),
        backend.runtime_lifecycles.clone(),
        backend.automations.clone(),
        backend.boss.clone(),
        backend.auto_prompts.clone(),
        backend.repo_maps.clone(),
        backend.data_dir.clone(),
    );
}

#[test]
fn runtime_generation_replacement_before_event_effects() {
    for managed in [false, true] {
        let root = std::env::temp_dir().join(format!("runtime-effect-race-{}", Uuid::new_v4()));
        let (mut backend, _, session_id, _, capture) = employee_finish_fixture(&root);
        if !managed {
            backend.boss =
                Arc::new(crate::boss::BossService::open(root.join("ordinary-boss")).unwrap());
        }
        let backend = Arc::new(backend);
        let old_id = backend.sessions.lock()[&session_id].runtime_id;
        let events = EventSink::detached().begin_session_runtime(session_id, old_id);
        let (observed, observation) = crossbeam_channel::bounded(1);
        let release = Arc::new(std::sync::Barrier::new(2));
        let waiting = release.clone();
        let once = std::sync::atomic::AtomicBool::new(false);
        let sessions = backend.sessions.clone();
        *backend.runtime_lifecycles.event_received.lock() =
            Some(Arc::new(move |session, runtime| {
                if runtime == old_id && !once.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    assert_eq!(sessions.lock()[&session].runtime_id, old_id);
                    observed.send(()).unwrap();
                    waiting.wait();
                }
            }));
        let (sender, receiver) = driver::test_event_channel();
        sender
            .send(DriverEvent::TurnFinished {
                success: true,
                summary: None,
                summary_i18n: None,
            })
            .unwrap();
        sender.send(DriverEvent::ProcessExited).unwrap();
        drop(sender);
        let old = {
            let backend = backend.clone();
            let events = events.clone();
            std::thread::spawn(move || {
                runtime_generation_forward(
                    &backend,
                    session_id,
                    old_id,
                    receiver,
                    events,
                    DriverHandle::from_control(capture),
                )
            })
        };
        observation.recv().unwrap();
        let new_id = Uuid::new_v4();
        let replacement_events = events.begin_session_runtime(session_id, new_id);
        let (new_sender, new_receiver) = driver::test_event_channel();
        let replacement = backend
            .register_runtime_forwarder(
                session_id,
                runtime_generation_entry(new_id, Arc::new(CaptureDriver::default()), &root),
                new_receiver,
                replacement_events,
            )
            .unwrap();
        let token = backend.agent.mint(session_id);
        backend
            .agent
            .enqueue(session_id, runtime_generation_prompt("replacement queue"));
        backend
            .agent
            .note_driver_event(session_id, &DriverEvent::TurnStarted);
        backend
            .repo_maps
            .0
            .lock()
            .sessions
            .insert(session_id, root.clone());
        let before = serde_json::to_value(&backend.task_state.lock().sessions).unwrap();
        release.wait();
        old.join().unwrap();
        assert_eq!(backend.agent.resolve(&token), Some(session_id));
        assert!(backend.agent.has_queued(session_id));
        assert!(backend.agent.has_open_turn(session_id));
        assert_eq!(backend.sessions.lock()[&session_id].runtime_id, new_id);
        assert_eq!(backend.repo_maps.0.lock().sessions[&session_id], root);
        assert_eq!(
            serde_json::to_value(&backend.task_state.lock().sessions).unwrap(),
            before
        );
        new_sender.send(DriverEvent::ProcessExited).unwrap();
        replacement.join().unwrap();
        std::fs::remove_dir_all(root).ok();
    }
}

#[test]
fn runtime_generation_idle_teardown_preserves_replacement() {
    let root = std::env::temp_dir().join(format!("runtime-idle-race-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let old_id = Uuid::new_v4();
    let old_driver = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        session_id,
        runtime_generation_entry(old_id, old_driver.clone(), &root),
    );
    let old_token = backend.agent.mint(session_id);
    backend
        .repo_maps
        .0
        .lock()
        .sessions
        .insert(session_id, root.clone());
    let events = EventSink::detached().begin_session_runtime(session_id, old_id);
    let driver = DriverHandle::from_control(old_driver.clone());
    let handoff = backend.reserve_driver_handoff(session_id, &driver).unwrap();
    assert!(backend.take_idle_runtime(session_id, old_id).is_none());
    assert!(
        reap_idle_runtimes(
            &backend.sessions,
            &backend.task_state,
            &backend.settings,
            &backend.agent,
            &backend.runtime_lifecycles,
            &backend.repo_maps,
            true,
        )
        .is_empty()
    );
    drop(handoff);
    let mut removed = reap_idle_runtimes(
        &backend.sessions,
        &backend.task_state,
        &backend.settings,
        &backend.agent,
        &backend.runtime_lifecycles,
        &backend.repo_maps,
        true,
    );
    assert_eq!(removed.len(), 1);
    assert_eq!(backend.agent.resolve(&old_token), None);
    assert!(
        !backend
            .repo_maps
            .0
            .lock()
            .sessions
            .contains_key(&session_id)
    );
    let new_id = Uuid::new_v4();
    let new_events = events.begin_session_runtime(session_id, new_id);
    let (sender, receiver) = driver::test_event_channel();
    let forward = backend
        .register_runtime_forwarder(
            session_id,
            runtime_generation_entry(new_id, Arc::new(CaptureDriver::default()), &root),
            receiver,
            new_events.clone(),
        )
        .unwrap();
    let token = backend.agent.mint(session_id);
    backend
        .agent
        .enqueue(session_id, runtime_generation_prompt("keep queued"));
    backend
        .repo_maps
        .0
        .lock()
        .sessions
        .insert(session_id, root.clone());
    new_events
        .send(WireDriverEvent::new("replacement", Value::Null))
        .unwrap();
    let (id, runtime, driver) = removed.pop().unwrap();
    evict_idle_runtime(id, runtime, driver, &events);
    assert_eq!(*old_driver.shutdowns.lock(), 1);
    assert_eq!(backend.agent.resolve(&token), Some(session_id));
    assert!(backend.agent.has_queued(session_id));
    assert_eq!(backend.repo_maps.0.lock().sessions[&session_id], root);
    assert_eq!(new_events.journaled_event_count(session_id), 1);
    assert!(
        backend
            .remove_runtime(session_id, Some(old_id), true)
            .is_none()
    );
    assert_eq!(backend.agent.resolve(&token), Some(session_id));
    sender.send(DriverEvent::ProcessExited).unwrap();
    forward.join().unwrap();
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn runtime_generation_exit_cleanup_holds_ownership_until_effects_finish() {
    for managed in [false, true] {
        let root = std::env::temp_dir().join(format!("runtime-exit-effect-{}", Uuid::new_v4()));
        let (backend, session_id) = runtime_generation_launch_fixture(&root, managed);
        let old_id = Uuid::new_v4();
        backend.sessions.lock().insert(
            session_id,
            runtime_generation_entry(old_id, Arc::new(CaptureDriver::default()), &root),
        );
        let old_token = backend.agent.mint(session_id);
        let (applying, application) = crossbeam_channel::bounded(1);
        let release = Arc::new(std::sync::Barrier::new(2));
        let waiting = release.clone();
        *backend.runtime_lifecycles.event_applying.lock() = Some(Arc::new(move |_, id| {
            if id == old_id {
                applying.send(()).unwrap();
                waiting.wait();
            }
        }));
        let backend = Arc::new(backend);
        let events = EventSink::detached().begin_session_runtime(session_id, old_id);
        let (sender, receiver) = driver::test_event_channel();
        sender.send(DriverEvent::ProcessExited).unwrap();
        drop(sender);
        let exiting = {
            let backend = backend.clone();
            let events = events.clone();
            std::thread::spawn(move || {
                runtime_generation_forward(
                    &backend,
                    session_id,
                    old_id,
                    receiver,
                    events,
                    DriverHandle::from_control(Arc::new(CaptureDriver::default())),
                );
            })
        };
        application
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        // Pause after ownership validation, at the start of the effects. A
        // competing registration must still be unable to acquire ownership.
        let lifecycle = backend.runtime_lifecycles.session(session_id);
        let held_during_effects = lifecycle.try_lock().is_none();
        let new_id = Uuid::new_v4();
        let events = events.begin_session_runtime(session_id, new_id);
        let (attempted, attempt) = crossbeam_channel::bounded(1);
        let replacing = {
            let backend = backend.clone();
            let root = root.clone();
            std::thread::spawn(move || {
                attempted.send(()).unwrap();
                let lifecycle = backend.runtime_lifecycles.session(session_id);
                let _owner = lifecycle.lock();
                let (sender, receiver) = driver::test_event_channel();
                let forward = backend
                    .register_runtime_forwarder(
                        session_id,
                        runtime_generation_entry(new_id, Arc::new(CaptureDriver::default()), &root),
                        receiver,
                        events,
                    )
                    .unwrap();
                let token = backend.agent.mint(session_id);
                backend
                    .agent
                    .enqueue(session_id, runtime_generation_prompt("replacement queue"));
                backend.repo_maps.0.lock().sessions.insert(session_id, root);
                (token, sender, forward)
            })
        };
        attempt
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        release.wait();
        exiting.join().unwrap();
        let (token, sender, forward) = replacing.join().unwrap();
        assert!(held_during_effects);
        assert_eq!(backend.agent.resolve(&old_token), None);
        assert_eq!(backend.agent.resolve(&token), Some(session_id));
        assert_eq!(backend.sessions.lock()[&session_id].runtime_id, new_id);
        assert!(backend.agent.has_queued(session_id));
        assert_eq!(backend.repo_maps.0.lock().sessions[&session_id], root);
        sender.send(DriverEvent::ProcessExited).unwrap();
        forward.join().unwrap();
        std::fs::remove_dir_all(root).ok();
    }
}

#[test]
fn runtime_exit_settles_a_turn_recorded_during_prompt_handoff() {
    let root = std::env::temp_dir().join(format!("runtime-exit-handoff-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let backend = Arc::new(backend);
    let runtime_id = Uuid::new_v4();
    let capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        session_id,
        runtime_generation_entry(runtime_id, capture.clone(), &root),
    );
    let driver = DriverHandle::from_control(capture);
    let handoff = backend.reserve_driver_handoff(session_id, &driver).unwrap();
    let (received, receipt) = crossbeam_channel::bounded(1);
    let (applied, application) = crossbeam_channel::bounded(1);
    *backend.runtime_lifecycles.event_received.lock() = Some(Arc::new(move |_, _| {
        received.send(()).unwrap();
    }));
    *backend.runtime_lifecycles.event_applying.lock() = Some(Arc::new(move |_, _| {
        applied.send(()).unwrap();
    }));
    let (sender, receiver) = driver::test_event_channel();
    sender.send(DriverEvent::ProcessExited).unwrap();
    drop(sender);
    let exiting = {
        let backend = backend.clone();
        let driver = driver.clone();
        std::thread::spawn(move || {
            runtime_generation_forward(
                &backend,
                session_id,
                runtime_id,
                receiver,
                EventSink::detached().begin_session_runtime(session_id, runtime_id),
                driver,
            );
        })
    };
    receipt
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    let applied_early = application
        .recv_timeout(std::time::Duration::from_millis(100))
        .is_ok();
    let lifecycle = backend.runtime_lifecycles.session(session_id);
    let lifecycle_available = lifecycle
        .try_lock_for(std::time::Duration::from_secs(2))
        .is_some();
    let turn_id = Uuid::new_v4();
    let message_id = Uuid::new_v4();
    persist_agent_prompt(
        &backend.task_state,
        &backend.task_store,
        session_id,
        "queued instruction",
        turn_id,
        message_id,
        None,
        None,
        false,
        None,
        None,
        false,
        false,
        &[],
    )
    .unwrap();
    drop(handoff);
    exiting.join().unwrap();
    assert!(!applied_early, "exit settled before the handoff finished");
    assert!(
        lifecycle_available,
        "exit held the runtime lock while waiting"
    );
    let mut state = backend.task_state.lock();
    let session = state
        .sessions
        .iter_mut()
        .find(|s| s.id == session_id)
        .unwrap();
    backend.task_store.hydrate(session).unwrap();
    assert!(
        session
            .messages
            .iter()
            .any(|message| message.id == message_id)
    );
    assert!(
        session
            .turns
            .iter()
            .any(|turn| turn.id == turn_id && turn.status != TurnStatus::Running)
    );
    assert!(session.active_turn_id().is_none());
    drop(state);
    assert!(!backend.sessions.lock().contains_key(&session_id));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn runtime_generation_current_exit_and_obsolete_close() {
    let root = std::env::temp_dir().join(format!("runtime-exit-close-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let old_id = Uuid::new_v4();
    let events = EventSink::detached().begin_session_runtime(session_id, old_id);
    backend.sessions.lock().insert(
        session_id,
        runtime_generation_entry(old_id, Arc::new(CaptureDriver::default()), &root),
    );
    let token = backend.agent.mint(session_id);
    backend
        .agent
        .enqueue(session_id, runtime_generation_prompt("old queue"));
    backend
        .repo_maps
        .0
        .lock()
        .sessions
        .insert(session_id, root.clone());
    let (sender, receiver) = driver::test_event_channel();
    sender.send(DriverEvent::ProcessExited).unwrap();
    drop(sender);
    runtime_generation_forward(
        &backend,
        session_id,
        old_id,
        receiver,
        events.clone(),
        DriverHandle::from_control(Arc::new(CaptureDriver::default())),
    );
    assert!(!backend.sessions.lock().contains_key(&session_id));
    assert_eq!(backend.agent.resolve(&token), None);
    assert!(!backend.agent.has_queued(session_id));
    assert!(
        !backend
            .repo_maps
            .0
            .lock()
            .sessions
            .contains_key(&session_id)
    );
    let new_id = Uuid::new_v4();
    let new_events = events.begin_session_runtime(session_id, new_id);
    let (sender, receiver) = driver::test_event_channel();
    let new_capture = Arc::new(CaptureDriver::default());
    let forward = backend
        .register_runtime_forwarder(
            session_id,
            runtime_generation_entry(new_id, new_capture.clone(), &root),
            receiver,
            new_events,
        )
        .unwrap();
    let token = backend.agent.mint(session_id);
    // Duplicate exit and a late CloseSession each name the obsolete owner.
    let (duplicate, receiver) = driver::test_event_channel();
    duplicate.send(DriverEvent::ProcessExited).unwrap();
    drop(duplicate);
    runtime_generation_forward(
        &backend,
        session_id,
        old_id,
        receiver,
        events.clone(),
        DriverHandle::from_control(Arc::new(CaptureDriver::default())),
    );
    backend
        .handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id,
                runtime_id: old_id,
                command: Command::CloseSession,
            },
            events,
            None,
        )
        .unwrap();
    assert_eq!(backend.agent.resolve(&token), Some(session_id));
    assert_eq!(backend.sessions.lock()[&session_id].runtime_id, new_id);
    assert_eq!(*new_capture.shutdowns.lock(), 0);
    sender.send(DriverEvent::ProcessExited).unwrap();
    forward.join().unwrap();
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn runtime_generation_teardown_fences_observed_events_and_new_launches() {
    runtime_generation_retirement_fences_observed_events(true);
}

#[test]
fn runtime_generation_removal_fences_observed_events_and_new_launches() {
    runtime_generation_retirement_fences_observed_events(false);
}

fn runtime_generation_retirement_fences_observed_events(shutdown: bool) {
    let root = std::env::temp_dir().join(format!("runtime-teardown-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let runtime_id = Uuid::new_v4();
    let capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        session_id,
        runtime_generation_entry(runtime_id, capture.clone(), &root),
    );
    let token = backend.agent.mint(session_id);
    backend
        .agent
        .enqueue(session_id, runtime_generation_prompt("old queue"));
    backend
        .repo_maps
        .0
        .lock()
        .sessions
        .insert(session_id, root.clone());
    let backend = Arc::new(backend);
    let (observed, observation) = crossbeam_channel::bounded(1);
    let release = Arc::new(std::sync::Barrier::new(2));
    let waiting = release.clone();
    let once = std::sync::atomic::AtomicBool::new(false);
    *backend.runtime_lifecycles.event_received.lock() = Some(Arc::new(move |_, _| {
        if !once.swap(true, std::sync::atomic::Ordering::SeqCst) {
            observed.send(()).unwrap();
            waiting.wait();
        }
    }));
    let events = EventSink::detached().begin_session_runtime(session_id, runtime_id);
    let (sender, receiver) = driver::test_event_channel();
    sender
        .send(DriverEvent::Connected {
            provider_cursor: Some(ProviderResumeCursor::Codex {
                thread_id: "obsolete".into(),
            }),
        })
        .unwrap();
    sender.send(DriverEvent::ProcessExited).unwrap();
    drop(sender);
    let forward = {
        let backend = backend.clone();
        let events = events.clone();
        let capture = capture.clone();
        std::thread::spawn(move || {
            runtime_generation_forward(
                &backend,
                session_id,
                runtime_id,
                receiver,
                events,
                DriverHandle::from_control(capture),
            )
        })
    };
    observation
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    if shutdown {
        backend.shutdown();
    } else {
        backend.remove_session(session_id).unwrap();
    }
    let before = serde_json::to_value(&backend.task_state.lock().sessions).unwrap();
    assert_eq!(*capture.shutdowns.lock(), 1);
    assert_eq!(backend.agent.resolve(&token), None);
    assert!(!backend.agent.has_queued(session_id));
    let new_id = Uuid::new_v4();
    let attempted = events.begin_session_runtime(session_id, new_id);
    attempted
        .send(WireDriverEvent::new("failed launch", Value::Null))
        .unwrap();
    let error =
        runtime_generation_start(&backend, session_id, new_id, &attempted, false).unwrap_err();
    if shutdown {
        assert!(error.to_string().contains("daemon is shutting down"));
    } else {
        assert!(error.to_string().contains("was removed"));
    }
    assert_eq!(attempted.journaled_event_count(session_id), 0);
    release.wait();
    forward.join().unwrap();
    assert!(backend.sessions.lock().is_empty());
    assert!(backend.repo_maps.0.lock().sessions.is_empty());
    assert_eq!(*capture.shutdowns.lock(), 1);
    assert_eq!(
        serde_json::to_value(&backend.task_state.lock().sessions).unwrap(),
        before
    );
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn received_codex_chat_retries_without_an_unconfirmed_cursor() {
    let root = std::env::temp_dir().join(format!("waku-chat-retry-{}", Uuid::new_v4()));
    let (mut backend, _) = surface_test_backend(&root);
    runtime_generation_configure_launch(&mut backend, &root);
    let delivery = crate::share::ChatDelivery {
        peer_id: "peer".into(),
        peer_name: "Maya".into(),
        title: "Release note".into(),
        text: "The release is on Tuesday.".into(),
    };
    let share_dir = root.join("share");
    std::fs::create_dir(&share_dir).unwrap();
    let session_id = create_chat_session(
        &backend.task_state,
        &backend.task_store,
        &share_dir,
        &delivery,
    )
    .unwrap();
    let cursor = ProviderResumeCursor::Codex {
        thread_id: "unconfirmed-thread".into(),
    };
    {
        let mut state = backend.task_state.lock();
        let session = state.session_mut(session_id).unwrap();
        session.provider = ProviderKind::Codex;
        session.provider_cursor = Some(cursor.clone());
        session.begin_turn("When is the release?");
        session.finish_active_turn(TurnStatus::Interrupted);
        session.pending_provider_context = None;
        session.status = SessionStatus::Failed;
        assert!(waku_protocol::provider_session::CodexHistoryRefresh::capture(session).is_none());
        backend.task_store.save(&mut state).unwrap();
    }
    let (launches, launch) = crossbeam_channel::unbounded();
    backend.runtime_test_start = Some(Arc::new(move |_, options, _| {
        launches.send(options.provider_cursor).unwrap();
        let capture = Arc::new(CaptureDriver::default());
        Ok(DriverHandle::from_control(capture))
    }));
    let events = EventSink::detached();
    backend.ensure_agent_runtime(session_id, &events).unwrap();
    assert!(launch.try_recv().unwrap().is_none());
    drop_detached(backend.remove_runtime(session_id, None, false));
    {
        let mut state = backend.task_state.lock();
        let session = state.session_mut(session_id).unwrap();
        session.begin_turn("When is the release?");
        session.mark_active_turn_provider_started();
        session.finish_active_turn(TurnStatus::Completed);
        backend.task_store.save(&mut state).unwrap();
    }
    backend.ensure_agent_runtime(session_id, &events).unwrap();
    assert_eq!(launch.try_recv().unwrap(), Some(cursor));
    drop(backend);
    std::fs::remove_dir_all(root).ok();
}

fn runtime_generation_launch_fixture(root: &Path, managed: bool) -> (WakuBackend, Uuid) {
    let (backend, session_id) = if managed {
        let (backend, _, session_id, _, _) = employee_finish_fixture(root);
        (backend, session_id)
    } else {
        surface_test_backend(root)
    };
    drop_detached(backend.remove_runtime(session_id, None, false));
    (backend, session_id)
}

fn runtime_generation_configure_launch(backend: &mut WakuBackend, root: &Path) {
    backend.set_daemon_address("http://127.0.0.1:1".into());
    // The controlled driver never executes the packaged CLI. Resolve only this
    // external dependency to a fixture path; credential creation stays real.
    backend.set_daemon_address("http://127.0.0.1:1".into());
    backend.runtime_test_cli = Some(root.join("controlled-agent-cli"));
    let binary = root.join("controlled-provider");
    std::fs::write(&binary, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let provider = backend.task_state.lock().sessions[0].provider;
    let mut settings = backend.settings.get();
    settings.provider_binary_overrides.insert(
        provider,
        root.join("controlled-provider").display().to_string(),
    );
    backend.settings.replace(settings).unwrap();
}

fn runtime_generation_start(
    backend: &WakuBackend,
    session_id: Uuid,
    runtime_id: Uuid,
    events: &EventSink,
    cold: bool,
) -> anyhow::Result<Uuid> {
    if cold {
        return backend
            .ensure_agent_runtime(session_id, events)
            .map(|(id, _)| id);
    }
    let cwd = backend.task_state.lock().projects[0].path.clone();
    backend.handle(
        Request {
            request_id: Uuid::new_v4(),
            session_id,
            runtime_id,
            command: Command::Start {
                options: waku_protocol::WireDriverStartOptions {
                    provider: "codex".into(),
                    binary: PathBuf::from("unused-controlled-driver"),
                    cwd,
                    mode: serde_json::to_value(crate::model::RuntimeMode::default())
                        .unwrap()
                        .as_str()
                        .unwrap()
                        .into(),
                    model: None,
                    reasoning_effort: None,
                    service_tier: None,
                    context_window: None,
                    agent_preset: None,
                    computer_use_enabled: false,
                    read_own_transcript: false,
                    provider_cursor: None,
                },
            },
        },
        events.for_session(session_id, runtime_id),
        None,
    )?;
    Ok(runtime_id)
}

#[test]
fn runtime_generation_both_launch_paths_install_before_immediate_events() {
    for (cold, managed) in [(false, false), (true, false), (false, true), (true, true)] {
        let root = std::env::temp_dir().join(format!("runtime-launch-{}", Uuid::new_v4()));
        let (mut backend, session_id) = runtime_generation_launch_fixture(&root, managed);
        runtime_generation_configure_launch(&mut backend, &root);
        let tokens = Arc::new(Mutex::new(Vec::new()));
        let minted = tokens.clone();
        let cursor = ProviderResumeCursor::Codex {
            thread_id: "immediate-thread".into(),
        };
        let connected = cursor.clone();
        backend.runtime_test_start = Some(Arc::new(move |_, options, sender| {
            minted
                .lock()
                .push(options.agent.as_ref().expect("scoped launch").token.clone());
            sender
                .send(DriverEvent::Connected {
                    provider_cursor: Some(connected.clone()),
                })
                .unwrap();
            sender.send(DriverEvent::ProcessExited).unwrap();
            Ok(DriverHandle::from_control(Arc::new(
                CaptureDriver::default(),
            )))
        }));
        let release = Arc::new(std::sync::Barrier::new(2));
        let waiting = release.clone();
        let (completed, completion) = crossbeam_channel::bounded(1);
        backend.runtime_test_forward = Some(Arc::new(move |name, forward| {
            let waiting = waiting.clone();
            let completed = completed.clone();
            std::thread::Builder::new().name(name).spawn(move || {
                waiting.wait();
                forward();
                completed.send(()).unwrap();
            })
        }));
        let id = Uuid::new_v4();
        let source = EventSink::detached();
        let events = if cold {
            source
        } else {
            source.begin_session_runtime(session_id, id)
        };
        let id = runtime_generation_start(&backend, session_id, id, &events, cold).unwrap();
        assert_eq!(backend.sessions.lock()[&session_id].runtime_id, id);
        assert_eq!(backend.agent.resolve(&tokens.lock()[0]), Some(session_id));
        assert!(
            backend
                .repo_maps
                .0
                .lock()
                .sessions
                .contains_key(&session_id)
        );
        release.wait();
        completion
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        assert_eq!(
            backend
                .task_state
                .lock()
                .session_mut(session_id)
                .unwrap()
                .provider_cursor,
            Some(cursor)
        );
        assert!(!backend.sessions.lock().contains_key(&session_id));
        assert_eq!(backend.agent.resolve(&tokens.lock()[0]), None);
        assert!(
            !backend
                .repo_maps
                .0
                .lock()
                .sessions
                .contains_key(&session_id)
        );
        assert_eq!(events.journaled_event_count(session_id), 0);
        std::fs::remove_dir_all(root).ok();
    }
}

#[test]
fn runtime_generation_preparation_failure_releases_minted_resources() {
    for cold in [false, true] {
        let root = std::env::temp_dir().join(format!("runtime-prepare-fail-{}", Uuid::new_v4()));
        let (mut backend, session_id) = surface_test_backend(&root);
        runtime_generation_configure_launch(&mut backend, &root);
        {
            let mut state = backend.task_state.lock();
            backend
                .task_store
                .hydrate(state.session_mut(session_id).unwrap())
                .unwrap();
            state.session_mut(session_id).unwrap().environment =
                crate::model::SessionEnvironment::Sandbox;
            state.mark_session_dirty(session_id);
            backend.task_store.save(&mut state).unwrap();
        }
        let mut settings = backend.settings.get();
        settings.sandbox_experiment_enabled = false;
        backend.settings.replace(settings).unwrap();
        let tokens = Arc::new(Mutex::new(Vec::new()));
        let minted = tokens.clone();
        backend.runtime_test_env = Some(Arc::new(move |env| minted.lock().push(env.token.clone())));
        backend.runtime_test_start = Some(Arc::new(|_, _, _| {
            panic!("preparation failure must not create a driver")
        }));
        let id = Uuid::new_v4();
        let source = EventSink::detached();
        let events = if cold {
            source
        } else {
            source.begin_session_runtime(session_id, id)
        };
        let error = runtime_generation_start(&backend, session_id, id, &events, cold).unwrap_err();
        assert!(
            error.to_string().contains("sandbox experiment is off"),
            "{error:#}"
        );
        assert_eq!(tokens.lock().len(), 1);
        assert_eq!(backend.agent.resolve(&tokens.lock()[0]), None);
        assert!(!backend.sessions.lock().contains_key(&session_id));
        assert!(
            !backend
                .repo_maps
                .0
                .lock()
                .sessions
                .contains_key(&session_id)
        );
        assert_eq!(events.journaled_event_count(session_id), 0);
        std::fs::remove_dir_all(root).ok();
    }
}

#[test]
fn runtime_generation_launch_failure_rolls_back_all_setup() {
    for (cold, managed) in [(false, false), (true, false), (false, true), (true, true)] {
        let root = std::env::temp_dir().join(format!("runtime-launch-fail-{}", Uuid::new_v4()));
        let (mut backend, session_id) = runtime_generation_launch_fixture(&root, managed);
        runtime_generation_configure_launch(&mut backend, &root);
        let tokens = Arc::new(Mutex::new(Vec::new()));
        let minted = tokens.clone();
        backend.runtime_test_start = Some(Arc::new(move |_, options, _| {
            minted
                .lock()
                .push(options.agent.as_ref().expect("scoped launch").token.clone());
            anyhow::bail!("injected provider launch failure")
        }));
        let id = Uuid::new_v4();
        let source = EventSink::detached();
        let events = if cold {
            source
        } else {
            source.begin_session_runtime(session_id, id)
        };
        let error = runtime_generation_start(&backend, session_id, id, &events, cold).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("injected provider launch failure")
        );
        assert_eq!(tokens.lock().len(), 1);
        assert_eq!(backend.agent.resolve(&tokens.lock()[0]), None);
        assert!(!backend.sessions.lock().contains_key(&session_id));
        assert!(
            !backend
                .repo_maps
                .0
                .lock()
                .sessions
                .contains_key(&session_id)
        );
        assert_eq!(events.journaled_event_count(session_id), 0);
        std::fs::remove_dir_all(root).ok();
    }
}

#[test]
fn runtime_generation_forwarder_failure_and_concurrent_replacement() {
    runtime_generation_concurrent_failure(false);
    runtime_generation_concurrent_failure(true);
}

fn runtime_generation_concurrent_failure(fail_driver: bool) {
    let root = std::env::temp_dir().join(format!("runtime-forward-fail-{}", Uuid::new_v4()));
    let (mut backend, session_id) = surface_test_backend(&root);
    runtime_generation_configure_launch(&mut backend, &root);
    let captures = Arc::new(Mutex::new(Vec::<Arc<CaptureDriver>>::new()));
    let tokens = Arc::new(Mutex::new(Vec::new()));
    let senders = Arc::new(Mutex::new(Vec::new()));
    let (entered, entry) = crossbeam_channel::bounded(1);
    let release = Arc::new(std::sync::Barrier::new(2));
    let start_entered = entered.clone();
    let start_wait = release.clone();
    let first_start = std::sync::atomic::AtomicBool::new(true);
    let (recorded, minted, channels) = (captures.clone(), tokens.clone(), senders.clone());
    backend.runtime_test_start = Some(Arc::new(move |_, options, sender| {
        minted
            .lock()
            .push(options.agent.as_ref().expect("scoped launch").token.clone());
        channels.lock().push(sender);
        if fail_driver && first_start.swap(false, std::sync::atomic::Ordering::SeqCst) {
            start_entered.send(()).unwrap();
            start_wait.wait();
            anyhow::bail!("injected provider launch failure");
        }
        let capture = Arc::new(CaptureDriver::default());
        recorded.lock().push(capture.clone());
        Ok(DriverHandle::from_control(capture))
    }));
    let waiting = release.clone();
    let first = std::sync::atomic::AtomicBool::new(true);
    let (completed, completion) = crossbeam_channel::bounded(1);
    backend.runtime_test_forward = Some(Arc::new(move |name, forward| {
        if !fail_driver && first.swap(false, std::sync::atomic::Ordering::SeqCst) {
            entered.send(()).unwrap();
            waiting.wait();
            drop(forward);
            return Err(std::io::Error::other("injected forwarder failure"));
        }
        let completed = completed.clone();
        std::thread::Builder::new().name(name).spawn(move || {
            forward();
            completed.send(()).unwrap();
        })
    }));
    let backend = Arc::new(backend);
    let old_id = Uuid::new_v4();
    let new_id = Uuid::new_v4();
    let events = EventSink::detached().begin_session_runtime(session_id, old_id);
    let failed = {
        let backend = backend.clone();
        let events = events.clone();
        std::thread::spawn(move || {
            runtime_generation_start(&backend, session_id, old_id, &events, false)
        })
    };
    entry
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    assert!(
        backend
            .runtime_lifecycles
            .session(session_id)
            .try_lock()
            .is_none()
    );
    // The newer stream is already active while the failed launch rolls back.
    let new_events = events.begin_session_runtime(session_id, new_id);
    new_events
        .send(WireDriverEvent::new("replacement", Value::Null))
        .unwrap();
    let (attempting, attempt) = crossbeam_channel::bounded(1);
    let replacement = {
        let backend = backend.clone();
        let events = new_events.clone();
        std::thread::spawn(move || {
            attempting.send(()).unwrap();
            runtime_generation_start(&backend, session_id, new_id, &events, false)
        })
    };
    attempt
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    release.wait();
    let error = failed.join().unwrap().unwrap_err();
    assert!(format!("{error:#}").contains(if fail_driver {
        "injected provider launch failure"
    } else {
        "injected forwarder failure"
    }));
    assert_eq!(replacement.join().unwrap().unwrap(), new_id);
    let replacement_index = if fail_driver {
        assert_eq!(captures.lock().len(), 1);
        0
    } else {
        assert_eq!(*captures.lock()[0].shutdowns.lock(), 1);
        1
    };
    assert_eq!(*captures.lock()[replacement_index].shutdowns.lock(), 0);
    assert_eq!(backend.agent.resolve(&tokens.lock()[0]), None);
    assert_eq!(backend.agent.resolve(&tokens.lock()[1]), Some(session_id));
    assert_eq!(backend.sessions.lock()[&session_id].runtime_id, new_id);
    assert!(
        backend
            .repo_maps
            .0
            .lock()
            .sessions
            .contains_key(&session_id)
    );
    assert_eq!(new_events.journaled_event_count(session_id), 1);
    assert!(senders.lock()[0].send(DriverEvent::ProcessExited).is_err());
    senders.lock()[1].send(DriverEvent::ProcessExited).unwrap();
    completion
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    assert!(!backend.sessions.lock().contains_key(&session_id));
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn runtime_generation_delayed_employee_settlement_rechecks_owner() {
    let root = std::env::temp_dir().join(format!("runtime-settle-race-{}", Uuid::new_v4()));
    let (backend, _, session_id, _, _) = employee_finish_fixture(&root);
    let backend = Arc::new(backend);
    let old_id = backend.sessions.lock()[&session_id].runtime_id;
    backend
        .runtime_lifecycles
        .session(session_id)
        .lock()
        .set(Some(old_id));
    let (observed, observation) = crossbeam_channel::bounded(1);
    let release = Arc::new(std::sync::Barrier::new(2));
    let waiting = release.clone();
    let settle = {
        let backend = backend.clone();
        std::thread::spawn(move || {
            assert_eq!(backend.sessions.lock()[&session_id].runtime_id, old_id);
            observed.send(()).unwrap();
            waiting.wait();
            backend
                .finish_runtime_employee(
                    session_id,
                    old_id,
                    waku_protocol::boss::EmployeeSettle::TurnFinished,
                )
                .unwrap();
        })
    };
    observation
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    let new_id = Uuid::new_v4();
    let events = EventSink::detached().begin_session_runtime(session_id, new_id);
    let (sender, receiver) = driver::test_event_channel();
    let forward = backend
        .register_runtime_forwarder(
            session_id,
            runtime_generation_entry(new_id, Arc::new(CaptureDriver::default()), &root),
            receiver,
            events,
        )
        .unwrap();
    let token = backend.agent.mint(session_id);
    let employee = serde_json::to_value(backend.boss.employee(session_id)).unwrap();
    release.wait();
    settle.join().unwrap();
    assert_eq!(
        serde_json::to_value(backend.boss.employee(session_id)).unwrap(),
        employee
    );
    assert_eq!(backend.agent.resolve(&token), Some(session_id));
    assert_eq!(backend.sessions.lock()[&session_id].runtime_id, new_id);
    sender.send(DriverEvent::ProcessExited).unwrap();
    forward.join().unwrap();
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn startup_runtime_events_are_forwarded_after_registration() {
    let root = std::env::temp_dir().join(format!("waku-startup-runtime-{}", Uuid::new_v4()));
    let (backend, _, session_id, _, capture) = employee_finish_fixture(&root);
    backend.sessions.lock().remove(&session_id);
    let runtime_id = Uuid::new_v4();
    let events = EventSink::detached().begin_session_runtime(session_id, runtime_id);
    let (sender, receiver) = driver::test_event_channel();
    let cursor = ProviderResumeCursor::Codex {
        thread_id: "fast-thread".into(),
    };
    sender
        .send(DriverEvent::Connected {
            provider_cursor: Some(cursor.clone()),
        })
        .unwrap();
    sender.send(DriverEvent::ProcessExited).unwrap();
    drop(sender);
    backend
        .register_runtime_forwarder(
            session_id,
            RuntimeEntry {
                mode: Default::default(),
                _admission: None,
                plan_gate: None,
                runtime_id,
                driver: DriverHandle::from_control(capture),
                stable: None,
                last_active: std::time::Instant::now(),
                resumable: false,
                computer_use_available: false,
                provider: ProviderKind::Codex,
                cwd: root.clone(),
            },
            receiver,
            events.clone(),
        )
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(
        backend
            .task_state
            .lock()
            .session_mut(session_id)
            .unwrap()
            .provider_cursor,
        Some(cursor)
    );
    assert!(!backend.sessions.lock().contains_key(&session_id));
    assert_eq!(events.journaled_event_count(session_id), 0);
    std::fs::remove_dir_all(root).ok();
}

/// Per-token deltas and process-output chunks stream live but never
/// journal: under heavy fan-out the journaled flood could saturate a
/// reconnecting client's bounded queue and get it kicked on the next
/// broadcast. Turn boundaries still journal, so replay keeps structure.
#[test]
fn streaming_deltas_do_not_enter_the_replay_journal() {
    let root = std::env::temp_dir().join(format!("waku-deltas-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let session_id = Uuid::new_v4();
    let runtime_id = Uuid::new_v4();
    let events = EventSink::detached().begin_session_runtime(session_id, runtime_id);
    let (wake, _wakes) = smol::channel::bounded(1);
    let (driver_events, event_receiver) = driver::event_channel(wake);
    let driver = DriverHandle::from_control(Arc::new(IdleDriver));
    let sessions = Arc::new(Mutex::new(HashMap::from([(
        session_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id,
            driver: driver.clone(),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: true,
            computer_use_available: false,
            provider: ProviderKind::Claude,
            cwd: PathBuf::new(),
        },
    )])));
    driver_events
        .send(DriverEvent::TextDelta("streamed".into()))
        .unwrap();
    driver_events
        .send(DriverEvent::ReasoningDelta("thought".into()))
        .unwrap();
    driver_events
        .send(DriverEvent::BackgroundWork(
            BackgroundWorkEvent::OutputDelta {
                key: crate::model::BackgroundWorkKey::new(
                    crate::model::BackgroundWorkKind::Process,
                    "proc-1",
                ),
                delta: "chunk".into(),
            },
        ))
        .unwrap();
    driver_events.send(DriverEvent::TurnStarted).unwrap();
    drop(driver_events);

    let task_state = Arc::new(Mutex::new(PersistedState::empty()));
    let task_store = Arc::new(StateStore::daemon(root.join("app.db")));
    forward_driver_events(
        session_id,
        runtime_id,
        event_receiver,
        events.clone(),
        driver,
        Arc::new(crate::agent::AgentState::default()),
        task_state.clone(),
        task_store.clone(),
        sessions.clone(),
        Arc::new(RuntimeLifecycles::default()),
        Arc::new(AutomationService::open(root.join("automations.json")).unwrap()),
        Arc::new(crate::boss::BossService::open(root.join("boss")).unwrap()),
        Arc::new(AutoPromptService::open(root.join("auto-prompts.json")).unwrap()),
        Arc::new((Mutex::new(RepoMaps::default()), Condvar::new())),
        root.clone(),
    );

    assert_eq!(events.journaled_event_count(session_id), 1);
    std::fs::remove_dir_all(&root).ok();
}

/// Removing a runtime must reach the driver's `begin_shutdown`: the
/// event forwarder keeps a `DriverHandle` clone alive until the driver
/// stops emitting, so teardown that waits on `Drop` would never signal
/// a provider still holding its session — Devin's `session_locked` on
/// the next resume.
#[test]
fn closing_a_session_begins_driver_shutdown_while_a_handle_is_held() {
    let root = std::env::temp_dir().join(format!("waku-close-shutdown-{}", Uuid::new_v4()));
    let (backend, session_id, _side_id) = read_scope_test_backend(&root);
    let runtime_id = Uuid::new_v4();
    let capture = Arc::new(CaptureDriver::default());
    // Stands in for the event forwarder's clone, which outlives removal.
    let forwarder_clone = DriverHandle::from_control(capture.clone());
    backend.sessions.lock().insert(
        session_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id,
            driver: DriverHandle::from_control(capture.clone()),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Devin,
            cwd: root.join("repo"),
        },
    );
    backend
        .handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id,
                runtime_id,
                command: Command::CloseSession,
            },
            EventSink::detached(),
            None,
        )
        .unwrap();
    assert!(backend.sessions.lock().is_empty());
    assert_eq!(
        *capture.shutdowns.lock(),
        1,
        "teardown signaled before the forwarder's clone dropped"
    );
    drop(forwarder_clone);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn guarded_start_preserves_existing_runtime_and_fences_internal_starts() {
    let root = std::env::temp_dir().join(format!("waku-guarded-start-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let runtime_id = Uuid::new_v4();
    let capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        session_id,
        runtime_generation_entry(runtime_id, capture.clone(), &root),
    );
    assert!(Backend::reserve_runtime_start_if_absent(&backend, session_id).is_err());
    assert_eq!(backend.sessions.lock()[&session_id].runtime_id, runtime_id);
    assert_eq!(*capture.shutdowns.lock(), 0);
    backend.sessions.lock().remove(&session_id);
    let reservation = Backend::reserve_runtime_start_if_absent(&backend, session_id).unwrap();
    let error = backend
        .ensure_agent_runtime(session_id, &EventSink::detached())
        .err()
        .expect("a reserved start must fence internal starts");
    assert!(error.to_string().contains("already starting"));
    assert!(Backend::reserve_runtime_start(&backend, session_id).is_err());
    drop(reservation);
    assert!(Backend::reserve_runtime_start_if_absent(&backend, session_id).is_ok());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn guarded_start_does_not_clear_memory_pressure_pause() {
    let root = std::env::temp_dir().join(format!("waku-guarded-pause-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    backend.memory_guard.pause_for_test(session_id);
    let result = backend.handle(
        Request {
            request_id: Uuid::new_v4(),
            session_id,
            runtime_id: Uuid::new_v4(),
            command: Command::StartIfAbsent {
                options: waku_protocol::WireDriverStartOptions {
                    provider: "codex".into(),
                    binary: PathBuf::from("unused-controlled-driver"),
                    cwd: root.clone(),
                    mode: serde_json::to_value(crate::model::RuntimeMode::default())
                        .unwrap()
                        .as_str()
                        .unwrap()
                        .into(),
                    model: None,
                    reasoning_effort: None,
                    service_tier: None,
                    context_window: None,
                    agent_preset: None,
                    computer_use_enabled: false,
                    read_own_transcript: false,
                    provider_cursor: None,
                },
            },
        },
        EventSink::detached(),
        None,
    );
    assert!(result.is_err());
    assert!(backend.memory_guard.paused(session_id));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn closing_a_session_during_prompt_handoff_preserves_the_runtime() {
    let root = std::env::temp_dir().join(format!("waku-close-handoff-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let runtime_id = Uuid::new_v4();
    let capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        session_id,
        runtime_generation_entry(runtime_id, capture.clone(), &root),
    );
    let driver = DriverHandle::from_control(capture.clone());
    let close = |id| {
        backend.handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id,
                runtime_id: id,
                command: Command::CloseSession,
            },
            EventSink::detached(),
            None,
        )
    };

    let handoff = backend.reserve_driver_handoff(session_id, &driver).unwrap();
    assert!(close(runtime_id).is_err());
    // A late close from an obsolete runtime remains a harmless no-op.
    assert!(close(Uuid::new_v4()).is_ok());
    assert_eq!(backend.sessions.lock()[&session_id].runtime_id, runtime_id);
    assert_eq!(*capture.shutdowns.lock(), 0);
    drop(handoff);

    let start = Backend::reserve_runtime_start(&backend, session_id).unwrap();
    assert!(close(runtime_id).is_err());
    drop(start);
    close(runtime_id).unwrap();
    assert!(!backend.sessions.lock().contains_key(&session_id));
    assert_eq!(*capture.shutdowns.lock(), 1);
    let initial_start = Backend::reserve_runtime_start(&backend, session_id).unwrap();
    assert!(close(Uuid::new_v4()).is_err());
    drop(initial_start);
    assert!(close(Uuid::new_v4()).is_ok());
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn removing_a_task_sweeps_its_daemon_terminals() {
    let root = std::env::temp_dir().join(format!("waku-sweep-{}", Uuid::new_v4()));
    let project_dir = root.join("repo");
    let worktree_dir = root.join("worktree");
    std::fs::create_dir_all(&project_dir).unwrap();
    std::fs::create_dir_all(&worktree_dir).unwrap();
    let store = StateStore::daemon(root.join("app.db"));
    let mut state = PersistedState::fresh(project_dir.clone());
    let project_id = state.projects[0].id;
    let local_id = state.sessions[0].id;
    // Blank sessions never reach the store; both fixtures need a turn.
    state.sessions[0].begin_turn("seed");
    state.sessions[0].finish_active_turn(TurnStatus::Completed);
    let mut worktree_session = state.new_session(project_id, ProviderKind::Codex);
    worktree_session.workspace = SessionWorkspace::Worktree {
        path: worktree_dir.clone(),
        name: "worktree".into(),
        branch: None,
        base_branch: None,
        adopted_by: None,
        borrowed: false,
    };
    worktree_session.begin_turn("seed");
    worktree_session.finish_active_turn(TurnStatus::Completed);
    let worktree_id = worktree_session.id;
    state.push_session(worktree_session);
    store.save(&mut state).unwrap();

    let backend = WakuBackend::new(
        DaemonSettingsStore::open(root.join("settings.json")).unwrap(),
        store,
    )
    .unwrap()
    .with_terminal_shell(alacritty_terminal::tty::Shell::new(
        "/bin/sh".into(),
        vec!["-c".into(), "while IFS= read -r line; do :; done".into()],
    ));
    let open = |terminal_id, cwd: PathBuf, owner| {
        backend
            .handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id: terminal_id,
                    runtime_id: terminal_id,
                    command: Command::OpenTerminal {
                        cwd,
                        cols: 80,
                        rows: 24,
                        owner,
                    },
                },
                EventSink::detached(),
                None,
            )
            .unwrap();
    };
    // One terminal owned by the local task at the shared project root,
    // one anonymous terminal inside the worktree, one outside both.
    let owned = Uuid::new_v4();
    let worktree_bound = Uuid::new_v4();
    let unrelated = Uuid::new_v4();
    open(owned, project_dir.clone(), Some(local_id));
    open(worktree_bound, worktree_dir.clone(), None);
    open(unrelated, root.clone(), None);
    assert_eq!(backend.terminals.lock().len(), 3);

    // Ownership sweeps even at the shared root, but the anonymous
    // worktree terminal survives — its workspace belongs to a live task.
    backend.remove_session(local_id).unwrap();
    assert!(!backend.terminals.lock().contains_key(&owned));
    assert!(backend.terminals.lock().contains_key(&worktree_bound));
    assert!(backend.terminals.lock().contains_key(&unrelated));

    // Removing the worktree task takes every terminal under its path,
    // tagged or not; the outside terminal is untouched.
    backend.remove_session(worktree_id).unwrap();
    assert!(!backend.terminals.lock().contains_key(&worktree_bound));
    assert!(backend.terminals.lock().contains_key(&unrelated));
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn the_idle_reaper_only_takes_runtimes_that_can_come_back() {
    let root = std::env::temp_dir().join(format!("waku-reaper-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let store = StateStore::daemon(root.join("app.db"));
    let mut state = PersistedState::fresh(root.join("repo"));
    let project_id = state.projects[0].id;
    let seed = |session: &mut AgentSession| {
        session.begin_turn("seed");
        session.mark_active_turn_provider_started();
        session.provider_cursor = Some(ProviderResumeCursor::Codex {
            thread_id: "thread".into(),
        });
        session.finish_active_turn(TurnStatus::Completed);
    };
    // Resumable and settled — the only runtime the reaper may take.
    let idle_id = state.sessions[0].id;
    seed(&mut state.sessions[0]);
    // Settled but holding no resume cursor — killing its provider would
    // lose the session context a restart cannot rebuild.
    let mut unresumable = state.new_session(project_id, ProviderKind::Codex);
    unresumable.begin_turn("seed");
    unresumable.finish_active_turn(TurnStatus::Completed);
    let unresumable_id = unresumable.id;
    state.push_session(unresumable);
    // Resumable but mid-turn.
    let mut working = state.new_session(project_id, ProviderKind::Codex);
    seed(&mut working);
    working.begin_turn("go");
    working.mark_active_turn_provider_started();
    working.status = SessionStatus::Working;
    let working_id = working.id;
    state.push_session(working);
    // Resumable and settled, with a prompt still parked for delivery.
    let mut queued = state.new_session(project_id, ProviderKind::Codex);
    seed(&mut queued);
    let queued_id = queued.id;
    state.push_session(queued);
    store.save(&mut state).unwrap();

    let settings = DaemonSettingsStore::open(root.join("settings.json")).unwrap();
    let mut doc = settings.get();
    doc.runtime_idle_timeout_secs = Some(60);
    settings.replace(doc).unwrap();
    let backend = WakuBackend::new(settings, store).unwrap();
    backend.agent.enqueue(
        queued_id,
        crate::agent::AgentPrompt {
            prompt: "parked".into(),
            transport: None,
            sender: None,
            queued_id: Some(Uuid::new_v4()),
            submission_id: None,
            context: None,
            hidden: false,
            report_trigger: None,
        },
    );

    // A two-minute-old stamp clears the configured minute. Resumability
    // rides on the runtime entry — the catalog rows could be skeletons.
    let driver = DriverHandle::from_control(Arc::new(IdleDriver));
    let sessions = Arc::new(Mutex::new(HashMap::from_iter(
        [idle_id, unresumable_id, working_id, queued_id]
            .into_iter()
            .map(|id| {
                (
                    id,
                    RuntimeEntry {
                        mode: Default::default(),
                        _admission: None,
                        plan_gate: None,
                        runtime_id: Uuid::new_v4(),
                        driver: driver.clone(),
                        stable: None,
                        last_active: std::time::Instant::now()
                            - std::time::Duration::from_secs(120),
                        resumable: id != unresumable_id,
                        computer_use_available: false,
                        provider: ProviderKind::Claude,
                        cwd: PathBuf::new(),
                    },
                )
            }),
    )));

    let evicted = reap_idle_runtimes(
        &sessions,
        &backend.task_state,
        &backend.settings,
        &backend.agent,
        &backend.runtime_lifecycles,
        &backend.repo_maps,
        false,
    );
    assert_eq!(evicted.len(), 1);
    assert_eq!(evicted[0].0, idle_id);
    let remaining = sessions.lock();
    assert!(!remaining.contains_key(&idle_id));
    assert!(remaining.contains_key(&unresumable_id));
    assert!(remaining.contains_key(&working_id));
    assert!(remaining.contains_key(&queued_id));
    drop(remaining);

    // A fresh stamp keeps even a resumable runtime.
    sessions.lock().insert(
        idle_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: driver.clone(),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: true,
            computer_use_available: false,
            provider: ProviderKind::Claude,
            cwd: PathBuf::new(),
        },
    );
    assert!(
        reap_idle_runtimes(
            &sessions,
            &backend.task_state,
            &backend.settings,
            &backend.agent,
            &backend.runtime_lifecycles,
            &backend.repo_maps,
            false
        )
        .is_empty()
    );

    // Under memory pressure the age gate lifts: the young resumable
    // runtime sheds while busy, queued, and unresumable work — the
    // protections that make eviction safe — stay untouched.
    let evicted = reap_idle_runtimes(
        &sessions,
        &backend.task_state,
        &backend.settings,
        &backend.agent,
        &backend.runtime_lifecycles,
        &backend.repo_maps,
        true,
    );
    assert_eq!(evicted.len(), 1);
    assert_eq!(evicted[0].0, idle_id);
    let remaining = sessions.lock();
    assert!(remaining.contains_key(&unresumable_id));
    assert!(remaining.contains_key(&working_id));
    assert!(remaining.contains_key(&queued_id));
    drop(remaining);

    // An explicit `0` disables eviction outright — pressure is a
    // reason to shed sooner, never a reason to override "never".
    let mut disabled = backend.settings.get();
    disabled.runtime_idle_timeout_secs = Some(0);
    backend.settings.replace(disabled).unwrap();
    sessions.lock().insert(
        idle_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: driver.clone(),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: true,
            computer_use_available: false,
            provider: ProviderKind::Claude,
            cwd: PathBuf::new(),
        },
    );
    assert!(
        reap_idle_runtimes(
            &sessions,
            &backend.task_state,
            &backend.settings,
            &backend.agent,
            &backend.runtime_lifecycles,
            &backend.repo_maps,
            true
        )
        .is_empty()
    );
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn an_agent_prompt_envelope_names_its_sending_task() {
    let mut state = PersistedState::empty();
    let target = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let target_id = target.id;
    let mut sender = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    sender.set_title("Fix the flaky test");
    let sender_id = sender.id;
    state.sessions.extend([target, sender]);
    let state = Mutex::new(state);

    // A task-to-task prompt names the sender and ends in the verbatim
    // prompt.
    let wrapped = agent_prompt_envelope(&state, target_id, Some(sender_id), "how is it going?")
        .expect("an attributed prompt wraps");
    assert!(wrapped.contains("the agent of another Goddard task"));
    assert!(wrapped.contains("\"Fix the flaky test\""));
    assert!(wrapped.contains(&sender_id.to_string()));
    assert!(wrapped.ends_with("\n\nhow is it going?"));

    // A side chat of the target gets the warmer relation.
    state
        .lock()
        .sessions
        .iter_mut()
        .find(|session| session.id == sender_id)
        .unwrap()
        .side_chat_of = Some(target_id);
    let wrapped = agent_prompt_envelope(&state, target_id, Some(sender_id), "hi")
        .expect("a side chat's prompt wraps");
    assert!(wrapped.contains("your side chat"));

    // Unattributed, self-addressed, and unknown senders.
    assert!(agent_prompt_envelope(&state, target_id, None, "hi").is_none());
    assert!(agent_prompt_envelope(&state, target_id, Some(target_id), "hi").is_none());
    let unknown = Uuid::new_v4();
    let wrapped = agent_prompt_envelope(&state, target_id, Some(unknown), "hi")
        .expect("a known sender id still wraps without its record");
    assert!(wrapped.contains(&unknown.to_string()));
    assert!(wrapped.contains("the agent of another Goddard task"));
}

#[test]
fn palette_task_allowlist_applies_before_the_search_limit() {
    let root = std::env::temp_dir().join(format!("waku-palette-scope-{}", Uuid::new_v4()));
    let store = StateStore::daemon(root.join("app.db"));
    let mut state = PersistedState::fresh(root.join("focused"));
    let wanted = state.sessions[0].id;
    state.sessions[0].begin_turn("needle");
    state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
    let other_project = Project::from_path(root.join("other"));
    for _ in 0..60 {
        let mut other = AgentSession::new(other_project.id, ProviderKind::Codex);
        other.begin_turn("needle");
        other.finish_active_turn(crate::model::TurnStatus::Completed);
        other.updated_at = i64::MAX as u64;
        state.push_session(other);
    }
    state.projects.push(other_project);
    store.save(&mut state).unwrap();
    let settings = DaemonSettingsStore::open(root.join("settings.json")).unwrap();
    let backend = WakuBackend::new(settings, store).unwrap();
    let hits = backend
        .search_session_messages(
            "needle",
            1,
            SessionMessageSearchScope::Active,
            None,
            None,
            Some(&[wanted]),
        )
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].session_id, wanted);
    assert!(
        backend
            .search_session_messages(
                "needle",
                1,
                SessionMessageSearchScope::Active,
                None,
                None,
                Some(&[]),
            )
            .unwrap()
            .is_empty()
    );
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn agent_search_stays_inside_the_callers_project() {
    let root = std::env::temp_dir().join(format!("waku-agent-search-{}", Uuid::new_v4()));
    let store = StateStore::daemon(root.join("app.db"));
    let mut state = PersistedState::fresh(root.join("repo"));
    // The caller's own task — its prompt does not carry the needle.
    let caller_id = state.sessions[0].id;
    let project_id = state.projects[0].id;
    let project_name = state.projects[0].name.clone();
    state.sessions[0].begin_turn("caller prompt");
    state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
    // A sibling in the same project carries it.
    let mut sibling = AgentSession::new(project_id, ProviderKind::Codex);
    sibling.begin_turn("the rare needle phrase");
    sibling.finish_active_turn(crate::model::TurnStatus::Completed);
    let sibling_id = sibling.id;
    state.push_session(sibling);
    // A task in another project matches the text but is out of scope.
    let other_project = Project::from_path(root.join("other"));
    let mut other = AgentSession::new(other_project.id, ProviderKind::Codex);
    other.begin_turn("the rare needle phrase");
    other.finish_active_turn(crate::model::TurnStatus::Completed);
    let other_id = other.id;
    state.projects.push(other_project.clone());
    state.push_session(other);
    store.save(&mut state).unwrap();

    let settings = DaemonSettingsStore::open(root.join("settings.json")).unwrap();
    let mut daemon_settings = settings.get();
    daemon_settings.agent_tools_enabled = true;
    settings.replace(daemon_settings).unwrap();
    let backend = WakuBackend::new(settings, store).unwrap();

    let hits = |query: &str, agent: Uuid| match backend
        .agent_search_sessions(Some(agent), Uuid::nil(), query, None)
        .unwrap()
    {
        ResponsePayload::AgentSessionSearch { hits } => hits,
        other => panic!("unexpected payload {other:?}"),
    };

    // The needle only surfaces the sibling, never the foreign project.
    assert_eq!(
        hits("rare needle", caller_id)
            .iter()
            .map(|hit| hit.task_id)
            .collect::<Vec<_>>(),
        vec![sibling_id]
    );
    // The same query scoped to the other project's task finds its own
    // sibling instead — the confinement follows the caller.
    assert_eq!(
        hits("rare needle", other_id)
            .iter()
            .map(|hit| hit.task_id)
            .collect::<Vec<_>>(),
        vec![other_id]
    );
    // Naming the caller's own project is accepted; naming a foreign
    // one is an error, not a silent empty result.
    assert_eq!(
        hits(&format!("project:{project_name} rare needle"), caller_id)
            .iter()
            .map(|hit| hit.task_id)
            .collect::<Vec<_>>(),
        vec![sibling_id]
    );
    assert!(
        backend
            .agent_search_sessions(
                Some(caller_id),
                Uuid::nil(),
                "project:other rare needle",
                None
            )
            .is_err()
    );
    // `status:` intersects the project allowlist: every task here is
    // idle, so `busy` finds nothing and an idle-only query lists both.
    assert!(hits("status:busy rare needle", caller_id).is_empty());
    let mut listed = hits("status:idle", caller_id)
        .iter()
        .map(|hit| hit.task_id)
        .collect::<Vec<_>>();
    listed.sort();
    let mut expected = vec![caller_id, sibling_id];
    expected.sort();
    assert_eq!(listed, expected);
    // An anonymous request has nothing to scope to.
    assert!(
        backend
            .agent_search_sessions(None, Uuid::nil(), "rare needle", None)
            .is_err()
    );

    std::fs::remove_dir_all(root).ok();
}

#[test]
fn boss_search_spans_every_project() {
    let root = std::env::temp_dir().join(format!("waku-boss-search-{}", Uuid::new_v4()));
    let store = StateStore::daemon(root.join("app.db"));
    let mut state = PersistedState::fresh(root.join("repo"));
    // The boss's own task carries no needle.
    let boss_id = state.sessions[0].id;
    let project_id = state.projects[0].id;
    state.sessions[0].begin_turn("boss prompt");
    state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
    // A sibling project task and a foreign project task both match.
    let mut sibling = AgentSession::new(project_id, ProviderKind::Codex);
    sibling.begin_turn("the rare needle phrase");
    sibling.finish_active_turn(crate::model::TurnStatus::Completed);
    let sibling_id = sibling.id;
    state.push_session(sibling);
    let other_project = Project::from_path(root.join("other"));
    let mut other = AgentSession::new(other_project.id, ProviderKind::Codex);
    other.begin_turn("the rare needle phrase");
    other.finish_active_turn(crate::model::TurnStatus::Completed);
    let other_id = other.id;
    state.projects.push(other_project.clone());
    state.push_session(other);
    store.save(&mut state).unwrap();

    let settings = DaemonSettingsStore::open(root.join("settings.json")).unwrap();
    let mut daemon_settings = settings.get();
    daemon_settings.agent_tools_enabled = true;
    settings.replace(daemon_settings).unwrap();
    let backend = WakuBackend::new(settings, store).unwrap();
    backend.boss.set_session_id(boss_id).unwrap();

    let search = |query: &str| match backend
        .agent_search_sessions(Some(boss_id), Uuid::nil(), query, None)
        .unwrap()
    {
        ResponsePayload::AgentSessionSearch { hits } => hits,
        other => panic!("unexpected payload {other:?}"),
    };

    // One query reaches both projects, and each hit names its project.
    let hits = search("rare needle");
    let mut found = hits.iter().map(|hit| hit.task_id).collect::<Vec<_>>();
    found.sort();
    let mut expected = vec![sibling_id, other_id];
    expected.sort();
    assert_eq!(found, expected);
    assert_eq!(
        hits.iter()
            .find(|hit| hit.task_id == other_id)
            .map(|hit| hit.project.as_str()),
        Some("other")
    );
    // `project:` may name any registered project, not just the boss's.
    assert_eq!(
        search("project:other rare needle")
            .iter()
            .map(|hit| hit.task_id)
            .collect::<Vec<_>>(),
        vec![other_id]
    );
    // An unknown project name is an error, not a silent empty result.
    assert!(
        backend
            .agent_search_sessions(
                Some(boss_id),
                Uuid::nil(),
                "project:ghost rare needle",
                None
            )
            .is_err()
    );

    std::fs::remove_dir_all(root).ok();
}

#[test]
fn employee_search_stays_inside_its_assigned_project() {
    let root = std::env::temp_dir().join(format!("waku-employee-search-{}", Uuid::new_v4()));
    let store = StateStore::daemon(root.join("app.db"));
    let mut state = PersistedState::fresh(root.join("repo"));
    // The boss session carries the needle too, but its project is not the
    // employee's — it must never surface in the employee's results.
    let boss_id = state.sessions[0].id;
    let boss_project_name = state.projects[0].name.clone();
    state.sessions[0].begin_turn("the rare needle phrase");
    state.sessions[0].finish_active_turn(crate::model::TurnStatus::Completed);
    // The employee's assigned project holds a sibling task with the needle.
    let assigned = Project::from_path(root.join("assigned"));
    let mut sibling = AgentSession::new(assigned.id, ProviderKind::Codex);
    sibling.begin_turn("the rare needle phrase");
    sibling.finish_active_turn(crate::model::TurnStatus::Completed);
    let sibling_id = sibling.id;
    // A third project the employee has no claim on also matches.
    let foreign = Project::from_path(root.join("foreign"));
    let mut outsider = AgentSession::new(foreign.id, ProviderKind::Codex);
    outsider.begin_turn("the rare needle phrase");
    outsider.finish_active_turn(crate::model::TurnStatus::Completed);
    let outsider_id = outsider.id;
    state.projects.push(assigned.clone());
    state.projects.push(foreign.clone());
    state.push_session(sibling);
    state.push_session(outsider);
    store.save(&mut state).unwrap();

    let settings = DaemonSettingsStore::open(root.join("settings.json")).unwrap();
    let mut daemon_settings = settings.get();
    daemon_settings.agent_tools_enabled = true;
    settings.replace(daemon_settings).unwrap();
    let backend = WakuBackend::new(settings, store).unwrap();
    backend.boss.set_session_id(boss_id).unwrap();
    let persona = backend.boss.document().personas[0].id;
    let employee = backend
        .boss
        .prepare_employee(
            boss_id,
            Some(persona),
            "Search audit".into(),
            None,
            false,
            waku_protocol::boss::EmployeeGoal::Goal,
            None,
        )
        .unwrap();
    let employee_id = employee.session_id;
    backend.boss.add_employee(employee).unwrap();
    let mut employee_session = AgentSession::new(assigned.id, ProviderKind::Codex);
    employee_session.id = employee_id;
    employee_session.begin_turn("employee prompt");
    employee_session.finish_active_turn(crate::model::TurnStatus::Completed);
    {
        let mut state = backend.task_state.lock();
        state.push_session(employee_session);
        backend.task_store.save(&mut state).unwrap();
    }

    let hits = |query: &str, agent: Uuid| match backend
        .agent_search_sessions(Some(agent), Uuid::nil(), query, None)
        .unwrap()
    {
        ResponsePayload::AgentSessionSearch { hits } => hits,
        other => panic!("unexpected payload {other:?}"),
    };

    // A plain query returns only the sibling: neither the boss's project nor
    // the foreign project leaks a hit, a snippet, or a task id.
    let found = hits("rare needle", employee_id);
    assert_eq!(
        found.iter().map(|hit| hit.task_id).collect::<Vec<_>>(),
        vec![sibling_id]
    );
    assert_eq!(found[0].project, assigned.name);
    assert!(found[0].snippet.contains("rare needle"));
    // A filters-only query lists every task in the assigned project — the
    // employee's own included — and nothing outside it.
    let mut listed = hits("status:idle", employee_id)
        .iter()
        .map(|hit| hit.task_id)
        .collect::<Vec<_>>();
    listed.sort();
    let mut expected = vec![employee_id, sibling_id];
    expected.sort();
    assert_eq!(listed, expected);
    // The boundary is derived server-side: naming the assigned project is
    // accepted, naming any other project — the boss's included — is an
    // error, and no token widens the scan beyond the caller's project.
    assert_eq!(
        hits(
            &format!("project:{} rare needle", assigned.name),
            employee_id
        )
        .iter()
        .map(|hit| hit.task_id)
        .collect::<Vec<_>>(),
        vec![sibling_id]
    );
    for query in [
        format!("project:{boss_project_name} rare needle"),
        format!("project:{} rare needle", foreign.name),
        "project:ghost rare needle".to_owned(),
    ] {
        assert!(
            backend
                .agent_search_sessions(Some(employee_id), Uuid::nil(), &query, None)
                .is_err(),
            "{query} should fail"
        );
    }
    // Over the same fixture the boss keeps its daemon-wide search.
    let mut reached = hits("rare needle", boss_id)
        .iter()
        .map(|hit| hit.task_id)
        .collect::<Vec<_>>();
    reached.sort();
    let mut expected = vec![boss_id, sibling_id, outsider_id];
    expected.sort();
    assert_eq!(reached, expected);

    std::fs::remove_dir_all(root).ok();
}

#[test]
fn boss_transcripts_capture_unopened_employee_turns_and_tool_output() {
    let root = std::env::temp_dir().join(format!("boss-transcript-{}", Uuid::new_v4()));
    let store = StateStore::daemon(root.join("app.db"));
    let state = Mutex::new(PersistedState::fresh(root.clone()));
    let session_id = state.lock().sessions[0].id;
    let events = vec![
        DriverEvent::PromptSubmitted {
            message: "Run release checks".into(),
            turn_id: Uuid::new_v4(),
            message_id: Uuid::new_v4(),
            sent_by_task: None,
            hidden: false,
            report_trigger: None,
            reference_context: None,
        },
        DriverEvent::TurnStarted,
        DriverEvent::TextDelta("Checking ".into()),
        DriverEvent::TextDelta("release".into()),
        DriverEvent::RichActivity(ActivityItem::new(
            Some("tool-1".into()),
            crate::model::ActivityKind::Tool,
            "Tests",
            None,
            false,
        )),
        DriverEvent::RichActivity(
            ActivityItem::new(
                Some("tool-1".into()),
                crate::model::ActivityKind::Tool,
                "Tests",
                None,
                true,
            )
            .with_output(Some("All checks passed".into())),
        ),
        DriverEvent::TextDelta("Ready".into()),
        DriverEvent::TurnFinished {
            success: true,
            summary: None,
            summary_i18n: None,
        },
    ];
    for event in events {
        record_boss_event(&state, &store, session_id, &event).unwrap();
    }
    let mut restored = store.load().unwrap();
    let session = restored
        .sessions
        .iter_mut()
        .find(|entry| entry.id == session_id)
        .unwrap();
    store.hydrate(session).unwrap();
    assert_eq!(
        session
            .messages
            .iter()
            .map(|entry| entry.content.as_str())
            .collect::<Vec<_>>(),
        vec!["Run release checks", "Checking release", "Ready"]
    );
    assert_eq!(session.transcript_blocks[0].activities.len(), 1);
    assert_eq!(
        session.transcript_blocks[0].activities[0].output.as_deref(),
        Some("All checks passed")
    );
    assert_eq!(session.turns[0].status, TurnStatus::Completed);
    assert!(!session.transcript_index().is_empty());
    let _ = std::fs::remove_dir_all(root);
}
#[test]
fn boss_chat_is_continuous_and_uses_a_private_workspace_without_user_projects() {
    use waku_protocol::boss::{BossOperation, BossResult};
    let root = std::env::temp_dir().join(format!("boss-chat-{}", Uuid::new_v4()));
    let (backend, _) = surface_test_backend(&root);
    backend.task_state.lock().projects.clear();
    let open = || {
        backend
            .handle_boss_operation(
                None,
                BossOperation::Open {
                    provider: ProviderKind::Codex,
                    model: None,
                    mode: Default::default(),
                },
                &EventSink::detached(),
            )
            .unwrap()
    };
    let BossResult::Session { session, project } = open() else {
        panic!("expected boss session")
    };
    let id = session.id;
    assert_eq!(session.project_id, backend.boss.document().identity.id);
    assert_eq!(project.path, backend.boss.owned_workspace().unwrap());
    assert!(project.path.is_dir());
    assert_eq!(project.path.file_name().unwrap(), "workspace");
    {
        let mut state = backend.task_state.lock();
        let session = state.session_mut(id).unwrap();
        session.begin_turn("Remember our conversation");
        session.push_message(crate::model::MessageRole::Assistant, "Ready to help");
        session.finish_active_turn(TurnStatus::Completed);
        backend.task_store.save(&mut state).unwrap();
    }
    let BossResult::Session {
        session: reopened,
        project: reopened_project,
    } = open()
    else {
        panic!("expected boss session")
    };
    assert_eq!(reopened.id, id);
    // The reply is the list projection — the transcript stays resident on
    // the daemon and the client hydrates it through the ordinary path.
    assert!(!reopened.detail_loaded);
    assert!(reopened.messages.is_empty());
    assert_eq!(reopened.project_id, project.id);
    assert_eq!(reopened_project.id, project.id);
    {
        let state = backend.task_state.lock();
        let resident = state
            .sessions
            .iter()
            .find(|session| session.id == id)
            .unwrap();
        assert!(resident.detail_loaded);
        assert_eq!(resident.messages.len(), 2);
    }
    // A row whose project drifted is repaired and re-saved on open; the
    // wire reply stays a projection either way.
    {
        let mut state = backend.task_state.lock();
        state
            .sessions
            .iter_mut()
            .find(|session| session.id == id)
            .unwrap()
            .project_id = Uuid::new_v4();
    }
    let BossResult::Session {
        session: repaired, ..
    } = open()
    else {
        panic!("expected boss session")
    };
    assert_eq!(repaired.id, id);
    assert!(!repaired.detail_loaded);
    assert_eq!(repaired.project_id, project.id);
    {
        let state = backend.task_state.lock();
        let resident = state
            .sessions
            .iter()
            .find(|session| session.id == id)
            .unwrap();
        assert_eq!(resident.project_id, project.id);
        assert_eq!(resident.messages.len(), 2);
    }
    let response = backend
        .handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id: Uuid::nil(),
                runtime_id: Uuid::nil(),
                command: Command::LoadTaskState,
            },
            EventSink::detached(),
            None,
        )
        .unwrap();
    let ResponsePayload::TaskState {
        projects, sessions, ..
    } = response
    else {
        panic!("expected catalog")
    };
    assert!(projects.is_empty());
    assert!(sessions.iter().any(|session| session.id == id));
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn visible_and_resume_prompts_require_the_selected_permission_mode() {
    for hidden in [false, true] {
        let root = std::env::temp_dir().join(format!("prompt-mode-{}", Uuid::new_v4()));
        let (mut backend, session_id) = surface_test_backend(&root);
        runtime_generation_configure_launch(&mut backend, &root);
        let capture = Arc::new(CaptureDriver::default());
        let runtime_id = Uuid::new_v4();
        let mut entry = runtime_generation_entry(runtime_id, capture.clone(), &root);
        entry.mode = RuntimeMode::FullAccess;
        backend.sessions.lock().insert(session_id, entry);
        let prompt = |runtime_id, mode| Request {
            request_id: Uuid::new_v4(),
            session_id,
            runtime_id,
            command: Command::Prompt {
                runtime_mode: Some(mode),
                prompt: "continue safely".into(),
                turn_id: None,
                message_id: None,
                hidden,
                attachments: Vec::new(),
            },
        };
        let turn_count = backend.task_state.lock().sessions[0].turns.len();
        let error = backend
            .handle(
                prompt(runtime_id, RuntimeMode::Ask),
                EventSink::detached(),
                None,
            )
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("permission mode is still changing")
        );
        assert!(capture.prompts.lock().is_empty());
        assert_eq!(
            backend.task_state.lock().sessions[0].turns.len(),
            turn_count,
            "a refused prompt must not create a running turn"
        );

        // Once the replacement is installed with the desired posture, the
        // same input is admitted for both Resume and ordinary sends.
        backend
            .handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id,
                    runtime_id,
                    command: Command::CloseSession,
                },
                EventSink::detached(),
                None,
            )
            .unwrap();
        let replacement = Arc::new(CaptureDriver::default());
        let fresh = replacement.clone();
        let senders = Arc::new(Mutex::new(Vec::new()));
        let keep_events = senders.clone();
        backend.runtime_test_start = Some(Arc::new(move |_, options, sender| {
            assert_eq!(options.mode, RuntimeMode::Ask);
            keep_events.lock().push(sender);
            Ok(DriverHandle::from_control(fresh.clone()))
        }));
        // The desktop's Start request carries the selection even before a
        // settings save arrives; a cold agent start would reload stored mode.
        let fresh_id = Uuid::new_v4();
        backend
            .handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id,
                    runtime_id: fresh_id,
                    command: Command::Start {
                        options: waku_protocol::WireDriverStartOptions {
                            provider: "codex".into(),
                            binary: root.join("controlled-provider"),
                            cwd: root.join("repo"),
                            mode: waku_protocol::encode_enum(RuntimeMode::Ask).unwrap(),
                            model: None,
                            reasoning_effort: None,
                            service_tier: None,
                            context_window: None,
                            agent_preset: None,
                            computer_use_enabled: false,
                            read_own_transcript: false,
                            provider_cursor: None,
                        },
                    },
                },
                EventSink::detached(),
                None,
            )
            .unwrap();
        backend
            .handle(
                prompt(fresh_id, RuntimeMode::Ask),
                EventSink::detached(),
                None,
            )
            .unwrap();
        assert!(capture.prompts.lock().is_empty());
        assert_eq!(replacement.prompts.lock().len(), 1);
        drop(backend);
        let _ = std::fs::remove_dir_all(root);
    }
}

/// A boss `terminal` op owes its intent to the client that prompted
/// the boss's turn: a visible prompt on a boss principal session
/// records the submitting subscriber, and the op resolves that
/// session's live runtime for the emit instead of dropping the event
/// on the request's nil runtime.
#[test]
fn boss_terminal_op_owes_the_prompting_client() {
    use waku_protocol::boss::{BossOperation, BossResult};
    let root = std::env::temp_dir().join(format!("boss-terminal-{}", Uuid::new_v4()));
    let (backend, supervisor) = surface_test_backend(&root);
    backend.boss.set_session_id(supervisor).unwrap();
    let runtime_id = Uuid::new_v4();
    backend.sessions.lock().insert(
        supervisor,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id,
            driver: DriverHandle::from_control(Arc::new(CaptureDriver::default())),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.clone(),
        },
    );

    // Hidden injections never re-attribute the session; the first
    // visible prompt records subscriber 7 as its client.
    let prompt = |hidden| {
        backend.handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id: supervisor,
                runtime_id,
                command: Command::Prompt {
                    runtime_mode: None,
                    prompt: "open me a shell".into(),
                    turn_id: None,
                    message_id: None,
                    hidden,
                    attachments: Vec::new(),
                },
            },
            EventSink::detached().with_source_subscriber(7),
            None,
        )
    };
    prompt(true).unwrap();
    assert!(backend.boss_prompt_subscribers.lock().is_empty());
    prompt(false).unwrap();
    assert_eq!(
        backend.boss_prompt_subscribers.lock().get(&supervisor),
        Some(&7)
    );

    let terminal = || BossOperation::Terminal {
        title: "Dev server".into(),
        cwd: "/work/app".into(),
        command: None,
    };
    // A non-principal caller is refused before any routing.
    assert!(
        backend
            .handle_boss_operation(Some(Uuid::new_v4()), terminal(), &EventSink::detached())
            .is_err()
    );
    let result = backend
        .handle_boss_operation(Some(supervisor), terminal(), &EventSink::detached())
        .unwrap();
    assert!(matches!(result, BossResult::TerminalRequested { .. }));

    // With the runtime gone the op reports the miss instead of
    // silently dropping the intent on a stale stream.
    backend.sessions.lock().remove(&supervisor);
    assert!(
        backend
            .handle_boss_operation(Some(supervisor), terminal(), &EventSink::detached())
            .is_err()
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_clean_employee_finish_retires_runtime_revokes_token_and_stays_silent() {
    let root = std::env::temp_dir().join(format!("boss-finish-{}", Uuid::new_v4()));
    let (backend, supervisor) = surface_test_backend(&root);
    backend.boss.set_session_id(supervisor).unwrap();
    let persona = backend.boss.document().personas[0].id;
    let employee = backend
        .boss
        .prepare_employee(
            supervisor,
            Some(persona),
            "Release checks".into(),
            None,
            false,
            waku_protocol::boss::EmployeeGoal::Goal,
            None,
        )
        .unwrap();
    let employee_id = employee.session_id;
    backend.boss.add_employee(employee).unwrap();
    let mut child = AgentSession::new(
        backend.task_state.lock().sessions[0].project_id,
        ProviderKind::Codex,
    );
    child.id = employee_id;
    child.begin_turn("Run tests");
    child.push_message(crate::model::MessageRole::Assistant, "Tests passed");
    child.finish_active_turn(TurnStatus::Completed);
    {
        let mut state = backend.task_state.lock();
        state.push_session(child);
        backend.task_store.save(&mut state).unwrap();
    }
    let parent_capture = Arc::new(CaptureDriver::default());
    let child_capture = Arc::new(CaptureDriver::default());
    for (id, capture) in [
        (supervisor, parent_capture.clone()),
        (employee_id, child_capture.clone()),
    ] {
        backend.sessions.lock().insert(
            id,
            RuntimeEntry {
                mode: Default::default(),
                _admission: None,
                plan_gate: None,
                runtime_id: Uuid::new_v4(),
                driver: DriverHandle::from_control(capture),
                stable: None,
                last_active: std::time::Instant::now(),
                resumable: false,
                computer_use_available: false,
                provider: ProviderKind::Codex,
                cwd: root.clone(),
            },
        );
    }
    let token = backend.agent.mint(employee_id);
    assert_eq!(backend.agent.resolve(&token), Some(employee_id));
    backend
        .finish_boss_employee(
            employee_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    backend
        .finish_boss_employee(
            employee_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    assert!(backend.boss.employee(employee_id).unwrap().expired());
    assert!(backend.agent.resolve(&token).is_none());
    assert!(!backend.sessions.lock().contains_key(&employee_id));
    assert_eq!(*child_capture.shutdowns.lock(), 1);
    // A goal's clean finish is silent: the employee's status and index
    // stay in `view` and `context`, but no prompt burns a supervisor
    // turn — the record lists on the client's Goals page instead.
    assert!(parent_capture.prompts.lock().is_empty());
    assert!(parent_capture.steers.lock().is_empty());
    assert!(backend.boss.require_active(employee_id).is_err());
    let _ = std::fs::remove_dir_all(root);
}

/// Boss fixture shared by the report-gating tests: the boss session is
/// live, one prepared goal employee sits on the roster with a finished
/// transcript, and capture drivers stand in for both runtimes. The goal
/// kind keeps a clean finish silent, so these tests only hear back when
/// something besides the kind forces a report.
fn employee_finish_fixture(
    root: &Path,
) -> (
    WakuBackend,
    Uuid,
    Uuid,
    Arc<CaptureDriver>,
    Arc<CaptureDriver>,
) {
    let (backend, supervisor) = surface_test_backend(root);
    backend.boss.set_session_id(supervisor).unwrap();
    let persona = backend.boss.document().personas[0].id;
    let employee = backend
        .boss
        .prepare_employee(
            supervisor,
            Some(persona),
            "Release checks".into(),
            None,
            false,
            waku_protocol::boss::EmployeeGoal::Goal,
            None,
        )
        .unwrap();
    let employee_id = employee.session_id;
    backend.boss.add_employee(employee).unwrap();
    let mut child = AgentSession::new(
        backend.task_state.lock().sessions[0].project_id,
        ProviderKind::Codex,
    );
    child.id = employee_id;
    child.begin_turn("Run tests");
    child.push_message(crate::model::MessageRole::Assistant, "Tests passed");
    child.finish_active_turn(TurnStatus::Completed);
    {
        let mut state = backend.task_state.lock();
        state.push_session(child);
        backend.task_store.save(&mut state).unwrap();
    }
    let parent_capture = Arc::new(CaptureDriver::default());
    let child_capture = Arc::new(CaptureDriver::default());
    for (id, capture) in [
        (supervisor, parent_capture.clone()),
        (employee_id, child_capture.clone()),
    ] {
        backend.sessions.lock().insert(
            id,
            RuntimeEntry {
                mode: Default::default(),
                _admission: None,
                plan_gate: None,
                runtime_id: Uuid::new_v4(),
                driver: DriverHandle::from_control(capture),
                stable: None,
                last_active: std::time::Instant::now(),
                resumable: false,
                computer_use_available: false,
                provider: ProviderKind::Codex,
                cwd: root.to_path_buf(),
            },
        );
    }
    (
        backend,
        supervisor,
        employee_id,
        parent_capture,
        child_capture,
    )
}

#[test]
fn queued_prompt_handoff_rejects_rewind_and_retired_drivers() {
    let root = std::env::temp_dir().join(format!("queue-rewind-{}", Uuid::new_v4()));
    let (backend, session_id, _, capture, _) = employee_finish_fixture(&root);
    let driver = DriverHandle::from_control(capture.clone());
    backend.agent.enqueue(
        session_id,
        crate::agent::AgentPrompt {
            prompt: "queued instruction".into(),
            transport: None,
            sender: None,
            queued_id: None,
            submission_id: None,
            context: None,
            hidden: false,
            report_trigger: None,
        },
    );

    let rewind = {
        let _state = backend.task_state.lock();
        backend
            .runtime_lifecycles
            .reserve_rewind(session_id)
            .unwrap()
    };
    assert!(
        backend
            .drain_agent_queue(session_id, &driver, &EventSink::detached())
            .is_err()
    );
    assert!(backend.agent.has_queued(session_id));
    drop(rewind);

    let drain = {
        let _state = backend.task_state.lock();
        backend
            .runtime_lifecycles
            .reserve_prompt_drain(session_id)
            .unwrap()
    };
    {
        let _state = backend.task_state.lock();
        assert!(
            backend
                .runtime_lifecycles
                .reserve_rewind(session_id)
                .is_err()
        );
    }
    assert!(Backend::reserve_runtime_start(&backend, session_id).is_err());
    drop(drain);
    let start = Backend::reserve_runtime_start(&backend, session_id).unwrap();
    assert!(backend.drain_agent_queue(session_id, &driver, &EventSink::detached()).is_err());
    {
        let _state = backend.task_state.lock();
        assert!(backend.runtime_lifecycles.reserve_rewind(session_id).is_err());
    }
    drop(start);

    let replacement = Arc::new(CaptureDriver::default());
    backend.sessions.lock().get_mut(&session_id).unwrap().driver =
        DriverHandle::from_control(replacement.clone());
    assert!(
        backend
            .drain_agent_queue(session_id, &driver, &EventSink::detached())
            .is_err()
    );
    assert!(backend.agent.has_queued(session_id));
    assert!(capture.prompts.lock().is_empty());
    backend
        .drain_agent_queue(
            session_id,
            &DriverHandle::from_control(replacement.clone()),
            &EventSink::detached(),
        )
        .unwrap();
    assert_eq!(replacement.prompts.lock().len(), 1);
    assert!(!backend.agent.has_queued(session_id));
    backend
        .agent
        .note_driver_event(session_id, &DriverEvent::TurnStarted);
    let replacement_driver = DriverHandle::from_control(replacement.clone());
    let rewind = {
        let _state = backend.task_state.lock();
        backend
            .runtime_lifecycles
            .reserve_rewind(session_id)
            .unwrap()
    };
    assert!(
        backend
            .send_agent_steer(
                &replacement_driver,
                session_id,
                "during rewind".into(),
                None
            )
            .is_err()
    );
    assert!(replacement.steers.lock().is_empty());
    drop(rewind);
    assert!(
        backend
            .send_agent_steer(&driver, session_id, "stale runtime".into(), None)
            .is_err()
    );
    backend
        .send_agent_steer(
            &replacement_driver,
            session_id,
            "current runtime".into(),
            None,
        )
        .unwrap();
    assert_eq!(replacement.steers.lock().as_slice(), &["current runtime"]);
    let handoff = backend
        .reserve_driver_handoff(session_id, &replacement_driver)
        .unwrap();
    let lifecycle = backend.runtime_lifecycles.session(session_id);
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let _owner = lifecycle.lock();
            locked_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        });
        locked_rx.recv().unwrap();
        let result = backend.send_agent_steer_reserved(
            &replacement_driver,
            session_id,
            "reserved redirect".into(),
            None,
            None,
            &handoff,
        );
        release_tx.send(()).unwrap();
        result.unwrap();
    });
    assert_eq!(
        replacement.steers.lock().last().unwrap(),
        "reserved redirect"
    );
    drop(handoff);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn refused_prompt_handoff_keeps_one_durable_queue_entry() {
    let root = std::env::temp_dir().join(format!("queue-handoff-retry-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        session_id,
        runtime_generation_entry(Uuid::new_v4(), capture.clone(), &root),
    );
    let driver = DriverHandle::from_control(capture.clone());
    let message = crate::model::QueuedMessage::agent("retry safely", None);
    let rewind = {
        let _state = backend.task_state.lock();
        backend
            .runtime_lifecycles
            .reserve_rewind(session_id)
            .unwrap()
    };
    backend
        .queue_agent_message(session_id, message.clone(), &EventSink::detached())
        .unwrap();
    assert!(capture.prompts.lock().is_empty());
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|task| task.id == session_id)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        assert_eq!(
            session
                .queued_messages
                .iter()
                .filter(|entry| entry.id == message.id)
                .count(),
            1
        );
    }
    drop(rewind);
    backend.agent.clear_session(session_id);
    *backend.task_state.lock() = backend.task_store.load().unwrap();
    backend
        .drain_agent_queue(session_id, &driver, &EventSink::detached())
        .unwrap();
    assert_eq!(capture.prompts.lock().len(), 1);
    backend
        .drain_agent_queue(session_id, &driver, &EventSink::detached())
        .unwrap();
    assert_eq!(capture.prompts.lock().len(), 1);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn failed_agent_runtime_start_keeps_ordinary_task_prompt_after_reload() {
    let root = std::env::temp_dir().join(format!("agent-launch-queue-{}", Uuid::new_v4()));
    let (mut backend, session_id) = surface_test_backend(&root);
    backend.set_daemon_address("http://127.0.0.1:1".into());
    backend.runtime_test_cli = Some("/usr/bin/true".into());
    let mut settings = backend.settings.get();
    settings
        .provider_binary_overrides
        .insert(ProviderKind::Codex, stub_binary(&root, "codex-stub"));
    backend.settings.replace(settings).unwrap();
    backend.runtime_test_start = Some(Arc::new(|_, _, _| {
        Err(anyhow::anyhow!("provider launch down"))
    }));
    let message = crate::model::QueuedMessage::agent("keep this prompt", None);
    let error = backend
        .queue_agent_message(session_id, message.clone(), &EventSink::detached())
        .unwrap_err();
    assert!(format!("{error:#}").contains("provider launch down"));
    let restored = backend
        .task_store
        .load_session_detail(session_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        restored
            .queued_messages
            .iter()
            .filter(|queued| queued.id == message.id)
            .count(),
        1
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn queued_agent_prompt_acknowledges_parked_work_when_runtime_start_fails() {
    for managed in [false, true] {
        let root = std::env::temp_dir().join(format!("agent-launch-ack-{}", Uuid::new_v4()));
        let (mut backend, session_id) = surface_test_backend(&root);
        if managed {
            backend.boss.set_session_id(session_id).unwrap();
        }
        backend.set_daemon_address("http://127.0.0.1:1".into());
        backend.runtime_test_cli = Some("/usr/bin/true".into());
        let mut settings = backend.settings.get();
        settings
            .provider_binary_overrides
            .insert(ProviderKind::Codex, stub_binary(&root, "codex-stub"));
        backend.settings.replace(settings).unwrap();
        backend.runtime_test_start = Some(Arc::new(|_, _, _| {
            Err(anyhow::anyhow!("provider launch down"))
        }));
        backend
            .queue_agent_prompt(
                session_id,
                "queued once".into(),
                None,
                &EventSink::detached(),
            )
            .unwrap();
        let restored = backend
            .task_store
            .load_session_detail(session_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            restored
                .queued_messages
                .iter()
                .filter(|message| message.content == "queued once")
                .count(),
            1
        );
        backend.agent.clear_session(session_id);
        *backend.task_state.lock() = backend.task_store.load().unwrap();
        let capture = Arc::new(CaptureDriver::default());
        backend.sessions.lock().insert(
            session_id,
            runtime_generation_entry(Uuid::new_v4(), capture.clone(), &root),
        );
        let driver = DriverHandle::from_control(capture.clone());
        for _ in 0..2 {
            backend
                .drain_agent_queue(session_id, &driver, &EventSink::detached())
                .unwrap();
        }
        assert_eq!(capture.prompts.lock().len(), 1);
        assert!(capture.prompts.lock()[0].contains("queued once"));
        drop(backend);
        let _ = std::fs::remove_dir_all(root);
    }
}

/// Point the boss pointer at a real but uninvolved session and admit the
/// fixture's supervisor as its employee, so reports keep landing on the
/// supervisor under the employee-supervisor steering contract — a Boss
/// chat would hold employee notifications behind its open turn instead.
/// The decoy gets a capture runtime: managed sessions refuse a cold start
/// without the daemon's bound address, which test backends never set.
fn detach_boss_session(backend: &WakuBackend, supervisor: Uuid) -> Uuid {
    let project_id = backend.task_state.lock().sessions[0].project_id;
    let decoy = AgentSession::new(project_id, ProviderKind::Codex);
    let decoy_id = decoy.id;
    {
        let mut state = backend.task_state.lock();
        state.push_session(decoy);
        backend.task_store.save(&mut state).unwrap();
    }
    backend.sessions.lock().insert(
        decoy_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(Arc::new(CaptureDriver::default())),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: std::env::temp_dir(),
        },
    );
    backend.boss.set_session_id(decoy_id).unwrap();
    let persona = backend.boss.document().personas[0].id;
    let mut employee = backend
        .boss
        .prepare_employee(
            decoy_id,
            Some(persona),
            "Supervisor".into(),
            None,
            false,
            waku_protocol::boss::EmployeeGoal::Goal,
            None,
        )
        .unwrap();
    employee.session_id = supervisor;
    backend.boss.add_employee(employee).unwrap();
    decoy_id
}

/// The settle signal classifies the expiry on the durable record —
/// every cause lands with its resumable verdict so a bare dead row
/// is never the whole story.
#[test]
fn the_settle_signal_classifies_the_expiry() {
    use waku_protocol::boss::{EmployeeSettle, ExpiryCause};
    for (settle, cause, resumable) in [
        (EmployeeSettle::TurnFinished, ExpiryCause::Finished, true),
        (
            EmployeeSettle::ProcessExited { mid_turn: true },
            ExpiryCause::ExitedMidTurn,
            true,
        ),
        (
            EmployeeSettle::ProcessExited { mid_turn: false },
            ExpiryCause::ExitedIdle,
            true,
        ),
        // An intentional stop ends the admission but stays resumable.
        (EmployeeSettle::Stopped, ExpiryCause::Stopped, true),
        (EmployeeSettle::LaunchFailed, ExpiryCause::Failed, true),
        (EmployeeSettle::Restarted, ExpiryCause::Restarted, true),
    ] {
        let root = std::env::temp_dir().join(format!("boss-settle-{cause:?}-{}", Uuid::new_v4()));
        let (backend, _supervisor, employee_id, _parent, _child) = employee_finish_fixture(&root);
        if matches!(settle, EmployeeSettle::Stopped) {
            backend.boss.mark_cancelled(employee_id).unwrap();
        }
        backend
            .finish_boss_employee(employee_id, false, settle)
            .unwrap();
        let expiry = backend.boss.employee(employee_id).unwrap().expiry.unwrap();
        assert_eq!(expiry.cause, cause, "{settle:?}");
        assert_eq!(expiry.resumable, resumable, "{settle:?}");
        assert_eq!(expiry.parked_prompts, 0, "{settle:?}");
        assert!(expiry.pending_question.is_none(), "{settle:?}");
        let _ = std::fs::remove_dir_all(root);
    }
}

/// A session that failed classifies its turn-finished settle as
/// `failed` rather than clean.
#[test]
fn a_failed_turn_settles_as_failed() {
    use waku_protocol::boss::{EmployeeSettle, ExpiryCause};
    let root = std::env::temp_dir().join(format!("boss-settle-fail-{}", Uuid::new_v4()));
    let (backend, _supervisor, employee_id, _parent, _child) = employee_finish_fixture(&root);
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == employee_id)
            .unwrap();
        session.status = SessionStatus::Failed;
        backend.task_store.save(&mut state).unwrap();
    }
    backend
        .finish_boss_employee(employee_id, false, EmployeeSettle::TurnFinished)
        .unwrap();
    assert_eq!(
        backend
            .boss
            .employee(employee_id)
            .unwrap()
            .expiry
            .unwrap()
            .cause,
        ExpiryCause::Failed
    );
    let _ = std::fs::remove_dir_all(root);
}

/// A prompt parked while the employee wound down upgrades the clean
/// settle to `parkedWork` — the record counts what never delivered.
#[test]
fn a_parked_prompt_settles_as_parked_work() {
    use waku_protocol::boss::{EmployeeSettle, ExpiryCause};
    let root = std::env::temp_dir().join(format!("boss-settle-parked-{}", Uuid::new_v4()));
    let (backend, supervisor, employee_id, _parent, _child) = employee_finish_fixture(&root);
    backend
        .agent
        .note_driver_event(employee_id, &DriverEvent::TurnStarted);
    // Seed a legacy persisted queue entry without applying new Boss routing.
    backend
        .queue_agent_prompt(
            employee_id,
            "queued while working".into(),
            Some(supervisor),
            &EventSink::detached(),
        )
        .unwrap();
    backend
        .finish_boss_employee(employee_id, false, EmployeeSettle::TurnFinished)
        .unwrap();
    let expiry = backend.boss.employee(employee_id).unwrap().expiry.unwrap();
    assert_eq!(expiry.cause, ExpiryCause::ParkedWork);
    assert_eq!(expiry.parked_prompts, 1);
    assert!(expiry.resumable);
    let _ = std::fs::remove_dir_all(root);
}

/// An `agentAsk` still unanswered at expiry upgrades the clean settle
/// to `unansweredAsk` and keeps the question text — while the parked
/// waiter drains as cancelled like before.
#[test]
fn an_unanswered_ask_settles_with_its_question() {
    use waku_protocol::boss::{EmployeeSettle, ExpiryCause};
    let root = std::env::temp_dir().join(format!("boss-settle-ask-{}", Uuid::new_v4()));
    let (backend, _supervisor, employee_id, _parent, _child) = employee_finish_fixture(&root);
    let (settled, settle_rx) = crossbeam_channel::bounded(1);
    assert!(backend.agent.try_park_ask(
        employee_id,
        "ask-1".into(),
        "Ship the release?".into(),
        settled
    ));
    backend
        .finish_boss_employee(employee_id, false, EmployeeSettle::TurnFinished)
        .unwrap();
    let expiry = backend.boss.employee(employee_id).unwrap().expiry.unwrap();
    assert_eq!(expiry.cause, ExpiryCause::UnansweredAsk);
    assert_eq!(
        expiry.pending_question.as_deref(),
        Some("Ship the release?")
    );
    assert!(expiry.resumable);
    assert!(matches!(
        settle_rx.try_recv(),
        Ok(crate::model::AgentAskOutcome::Cancelled)
    ));
    let _ = std::fs::remove_dir_all(root);
}

/// An interrupted settle reports even when the work kind would keep
/// a clean finish silent: the cause, the resumable verdict, and the
/// resume command land on the supervisor — marked `interrupted`.
#[test]
fn an_interrupted_goal_employee_reports_its_cause() {
    use crate::model::ReportTriggerKind;
    use waku_protocol::boss::EmployeeSettle;
    let root = std::env::temp_dir().join(format!("boss-report-restart-{}", Uuid::new_v4()));
    let (backend, supervisor, employee_id, parent_capture, _child) = employee_finish_fixture(&root);
    backend
        .finish_boss_employee(employee_id, false, EmployeeSettle::Restarted)
        .unwrap();
    let prompts = parent_capture.prompts.lock();
    assert_eq!(
        prompts.len(),
        1,
        "the interruption reports despite Goal kind"
    );
    assert!(prompts[0].contains("daemon restart"), "{}", prompts[0]);
    assert!(prompts[0].contains("resumable"), "{}", prompts[0]);
    assert!(prompts[0].contains(&employee_id.to_string()));
    drop(prompts);
    let state = backend.task_state.lock();
    let session = state
        .sessions
        .iter()
        .find(|session| session.id == supervisor)
        .unwrap();
    let report = session
        .messages
        .iter()
        .find(|message| message.report_trigger.is_some())
        .expect("the delivered report carries its trigger");
    assert_eq!(
        report.report_trigger.as_ref().unwrap().kind,
        ReportTriggerKind::Interrupted
    );
    let _ = std::fs::remove_dir_all(root);
}

/// A supervisor's own stop reports nothing — the marked cancel reads
/// as terminal intent, not a surprise the boss needs to hear about.
#[test]
fn a_stopped_employee_sends_no_report() {
    use waku_protocol::boss::EmployeeSettle;
    let root = std::env::temp_dir().join(format!("boss-report-stop-{}", Uuid::new_v4()));
    let (backend, _supervisor, employee_id, parent_capture, _child) =
        employee_finish_fixture(&root);
    backend.boss.mark_cancelled(employee_id).unwrap();
    backend
        .finish_boss_employee(employee_id, true, EmployeeSettle::Stopped)
        .unwrap();
    assert!(parent_capture.prompts.lock().is_empty());
    assert!(parent_capture.steers.lock().is_empty());
    let _ = std::fs::remove_dir_all(root);
}

/// Leftover prompt work on an otherwise-clean settle still reports —
/// the supervisor hears the parked count.
#[test]
fn a_parked_work_expiry_reports_the_count() {
    use waku_protocol::boss::EmployeeSettle;
    let root = std::env::temp_dir().join(format!("boss-report-parked-{}", Uuid::new_v4()));
    let (backend, supervisor, employee_id, parent_capture, _child) = employee_finish_fixture(&root);
    backend
        .agent
        .note_driver_event(employee_id, &DriverEvent::TurnStarted);
    // Seed a legacy persisted queue entry without applying new Boss routing.
    backend
        .queue_agent_prompt(
            employee_id,
            "queued while working".into(),
            Some(supervisor),
            &EventSink::detached(),
        )
        .unwrap();
    backend
        .finish_boss_employee(employee_id, false, EmployeeSettle::TurnFinished)
        .unwrap();
    let prompts = parent_capture.prompts.lock();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("1 parked prompt"), "{}", prompts[0]);
    let _ = std::fs::remove_dir_all(root);
}

/// An unanswered ask reports its question text — the supervisor sees
/// what the user was being asked when the employee expired.
#[test]
fn an_unanswered_ask_expiry_reports_the_question() {
    use waku_protocol::boss::EmployeeSettle;
    let root = std::env::temp_dir().join(format!("boss-report-ask-{}", Uuid::new_v4()));
    let (backend, _supervisor, employee_id, parent_capture, _child) =
        employee_finish_fixture(&root);
    let (settled, _settle_rx) = crossbeam_channel::bounded(1);
    backend.agent.try_park_ask(
        employee_id,
        "ask-1".into(),
        "Ship the release?".into(),
        settled,
    );
    backend
        .finish_boss_employee(employee_id, false, EmployeeSettle::TurnFinished)
        .unwrap();
    let prompts = parent_capture.prompts.lock();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("unanswered question"), "{}", prompts[0]);
    assert!(prompts[0].contains("Ship the release?"), "{}", prompts[0]);
    let _ = std::fs::remove_dir_all(root);
}

/// An interruption report takes the steer path — a supervisor mid-turn
/// hears about the expired employee immediately rather than after its
/// queue drains.
#[test]
fn an_interruption_report_steers_into_a_busy_supervisor() {
    use waku_protocol::boss::EmployeeSettle;
    let root = std::env::temp_dir().join(format!("boss-report-steer-{}", Uuid::new_v4()));
    let (backend, supervisor, employee_id, parent_capture, _child) = employee_finish_fixture(&root);
    detach_boss_session(&backend, supervisor);
    backend
        .agent
        .note_driver_event(supervisor, &DriverEvent::TurnStarted);
    backend
        .agent
        .note_driver_event(supervisor, &DriverEvent::TurnParked);
    backend
        .finish_boss_employee(employee_id, false, EmployeeSettle::Restarted)
        .unwrap();
    assert_eq!(parent_capture.steers.lock().len(), 1);
    assert!(parent_capture.prompts.lock().is_empty());
    let _ = std::fs::remove_dir_all(root);
}

/// A `finishing` record recovered after a restart keeps the cause it
/// began with — the tail refills leftovers rather than relabelling
/// the settle.
#[test]
fn a_recovered_finish_keeps_its_recorded_cause() {
    use waku_protocol::boss::{EmployeeSettle, ExpiryCause};
    let root = std::env::temp_dir().join(format!("boss-settle-recover-{}", Uuid::new_v4()));
    let (backend, _supervisor, employee_id, _parent, _child) = employee_finish_fixture(&root);
    backend
        .boss
        .begin_finishing(employee_id, false, false, ExpiryCause::ExitedMidTurn)
        .unwrap();
    // Recovery drives the tail directly with the restart signal.
    backend
        .finish_boss_employee_tail(
            employee_id,
            &backend.boss.employee(employee_id).unwrap(),
            EmployeeSettle::Restarted,
        )
        .unwrap();
    assert_eq!(
        backend
            .boss
            .employee(employee_id)
            .unwrap()
            .expiry
            .unwrap()
            .cause,
        ExpiryCause::ExitedMidTurn
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn workspace_transition_suppresses_turn_settlement_without_expiring() {
    use waku_protocol::boss::EmployeeSettle;
    let root = std::env::temp_dir().join(format!("boss-workspace-settle-{}", Uuid::new_v4()));
    let (backend, _, employee_id, _, child) = employee_finish_fixture(&root);
    backend
        .boss
        .set_workspace_transition(employee_id, true)
        .unwrap();
    backend
        .queue_agent_prompt(
            employee_id,
            "follow-up during move".into(),
            None,
            &EventSink::detached(),
        )
        .unwrap();
    assert!(backend.agent.has_queued(employee_id));
    assert!(
        child.prompts.lock().is_empty(),
        "follow-ups must not reach the old workspace"
    );
    backend
        .finish_boss_employee(employee_id, false, EmployeeSettle::TurnFinished)
        .unwrap();
    let employee = backend.boss.employee(employee_id).unwrap();
    assert!(employee.workspace_transition);
    assert!(!employee.expired());
    assert!(employee.expiry.is_none());
    assert!(backend.sessions.lock().contains_key(&employee_id));
    assert_eq!(*child.shutdowns.lock(), 0);
    backend
        .boss
        .set_workspace_transition(employee_id, false)
        .unwrap();
    backend
        .finish_boss_employee(employee_id, false, EmployeeSettle::TurnFinished)
        .unwrap();
    assert!(backend.boss.employee(employee_id).unwrap().expired());
    assert_eq!(*child.shutdowns.lock(), 1);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn workspace_transition_recovers_as_restart_interruption() {
    use waku_protocol::boss::ExpiryCause;
    let root = std::env::temp_dir().join(format!("boss-workspace-recover-{}", Uuid::new_v4()));
    let (mut backend, _, employee_id, _, child) = employee_finish_fixture(&root);
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == employee_id)
            .unwrap();
        session.begin_turn("Move interrupted during active work");
        session.status = SessionStatus::Working;
        state.mark_session_dirty(employee_id);
        backend.task_store.save(&mut state).unwrap();
    }
    backend
        .agent
        .note_driver_event(employee_id, &DriverEvent::TurnStarted);
    backend
        .boss
        .set_workspace_transition(employee_id, true)
        .unwrap();
    let token = backend.agent.mint(employee_id);
    // Reopen the persisted Boss document, as daemon startup does. The
    // interrupted employee must be recoverable rather than skipped as expired.
    backend.boss = Arc::new(crate::boss::BossService::open(root.join("boss")).unwrap());
    assert!(
        backend
            .boss
            .employee(employee_id)
            .unwrap()
            .workspace_transition
    );
    assert!(backend.boss.require_active(employee_id).is_err());
    let (recover, pending) = crossbeam_channel::bounded(1);
    backend.boss.set_recover_employee(Arc::new(move |id| {
        recover.send(id).unwrap();
        Ok(())
    }));
    backend.boss.recover_interrupted();
    assert_eq!(
        pending
            .recv_timeout(std::time::Duration::from_secs(1))
            .unwrap(),
        employee_id
    );
    backend.recover_boss_employee(employee_id).unwrap();
    let employee = backend.boss.employee(employee_id).unwrap();
    assert!(employee.expired());
    assert!(!employee.workspace_transition);
    assert_eq!(employee.expiry.unwrap().cause, ExpiryCause::Restarted);
    assert!(!backend.sessions.lock().contains_key(&employee_id));
    assert_eq!(*child.shutdowns.lock(), 1);
    assert!(backend.agent.resolve(&token).is_none());
    assert!(!backend.agent.has_open_turn(employee_id));
    assert_eq!(
        backend
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|session| session.id == employee_id)
            .unwrap()
            .turns
            .last()
            .unwrap()
            .status,
        TurnStatus::Interrupted
    );
    assert_eq!(
        backend
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|session| session.id == employee_id)
            .unwrap()
            .status,
        SessionStatus::Idle
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn workspace_transition_cannot_revive_a_stopped_employee() {
    use waku_protocol::boss::EmployeeSettle;
    let root = std::env::temp_dir().join(format!("boss-workspace-stop-{}", Uuid::new_v4()));
    let (backend, _, employee_id, _, child) = employee_finish_fixture(&root);
    backend
        .boss
        .set_workspace_transition(employee_id, true)
        .unwrap();
    backend
        .finish_boss_employee(employee_id, false, EmployeeSettle::Stopped)
        .unwrap();
    assert!(backend.boss.employee(employee_id).unwrap().expired());
    assert!(
        backend
            .boss
            .set_workspace_transition(employee_id, false)
            .is_err()
    );
    assert_eq!(*child.shutdowns.lock(), 1);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_flagged_employee_finish_delivers_the_index() {
    let root = std::env::temp_dir().join(format!("boss-flagged-{}", Uuid::new_v4()));
    let (backend, _supervisor, employee_id, parent_capture, _child) =
        employee_finish_fixture(&root);
    backend
        .boss
        .set_employee_blocker(employee_id, "needs a release call".into())
        .unwrap();
    backend
        .finish_boss_employee(
            employee_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    backend
        .finish_boss_employee(
            employee_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    let prompts = parent_capture.prompts.lock();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains(&employee_id.to_string()));
    assert!(prompts[0].contains("flagged a blocker: needs a release call"));
    assert!(prompts[0].contains("turn 1"));
    assert!(prompts[0].contains("Tests passed"));
    drop(prompts);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_failed_employee_finish_delivers_the_index() {
    let root = std::env::temp_dir().join(format!("boss-failed-{}", Uuid::new_v4()));
    let (backend, _supervisor, employee_id, parent_capture, _child) =
        employee_finish_fixture(&root);
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == employee_id)
            .unwrap();
        session.status = SessionStatus::Failed;
        backend.task_store.save(&mut state).unwrap();
    }
    backend
        .finish_boss_employee(
            employee_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    let prompts = parent_capture.prompts.lock();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains(&employee_id.to_string()));
    // A failed finish keeps its status instead of washing to idle.
    assert_eq!(
        backend
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|session| session.id == employee_id)
            .unwrap()
            .status,
        SessionStatus::Failed
    );
    let _ = std::fs::remove_dir_all(root);
}

/// The report's wake marker data lands with the delivered prompt: the
/// session document's hidden message carries the event-time snapshot
/// and the turn it opened — the transcript's durable event→turn record.
#[test]
fn an_errand_finish_marks_the_turn_it_opened() {
    use crate::model::{ReportTriggerBoundary, ReportTriggerKind};
    let root = std::env::temp_dir().join(format!("boss-trigger-{}", Uuid::new_v4()));
    let (backend, supervisor, employee_id, parent_capture, _child) = employee_finish_fixture(&root);
    backend
        .boss
        .set_employee_goal(employee_id, waku_protocol::boss::EmployeeGoal::Errand)
        .unwrap();
    let employee = backend.boss.employee(employee_id).unwrap();
    backend
        .finish_boss_employee(
            employee_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    assert_eq!(parent_capture.prompts.lock().len(), 1);

    let state = backend.task_state.lock();
    let session = state
        .sessions
        .iter()
        .find(|session| session.id == supervisor)
        .unwrap();
    let turn_id = session.active_turn_id().expect("the report opened a turn");
    let report = session
        .messages
        .iter()
        .find(|message| message.report_trigger.is_some())
        .expect("the delivered report carries its trigger");
    assert!(report.hidden);
    assert_eq!(report.turn_id, Some(turn_id));
    assert_eq!(report.sent_by_task, Some(employee_id));
    let trigger = report.report_trigger.as_ref().unwrap();
    assert_eq!(trigger.boundary, ReportTriggerBoundary::Opening);
    assert_eq!(trigger.kind, ReportTriggerKind::Finished);
    assert_eq!(trigger.employee, employee_id);
    assert_eq!(trigger.employee_name, employee.identity.name);
    assert_eq!(trigger.job_title, employee.job_title);
    assert_eq!(trigger.event_id, report.id);
    let _ = std::fs::remove_dir_all(root);
}

/// A blocker reported while the supervisor's turn is parked steers in:
/// the pending steer and the transcript record it writes both keep the
/// trigger, marked at the steer boundary rather than a turn opening.
#[test]
fn a_blocker_steer_marks_its_accepted_boundary() {
    use crate::model::{ReportTriggerBoundary, ReportTriggerKind};
    let root = std::env::temp_dir().join(format!("boss-steer-{}", Uuid::new_v4()));
    let (backend, supervisor, employee_id, parent_capture, _child) = employee_finish_fixture(&root);
    detach_boss_session(&backend, supervisor);
    // The supervisor's turn is open and parked — the steer lands in it
    // rather than opening a fresh turn.
    backend
        .agent
        .note_driver_event(supervisor, &DriverEvent::TurnStarted);
    backend
        .agent
        .note_driver_event(supervisor, &DriverEvent::TurnParked);
    backend
        .handle_boss_operation(
            Some(employee_id),
            waku_protocol::boss::BossOperation::ReportBlocker {
                message: "red build".into(),
            },
            &EventSink::detached(),
        )
        .unwrap();
    assert_eq!(parent_capture.steers.lock().len(), 1);

    let steer = backend
        .agent
        .take_pending_steer(supervisor, &parent_capture.steers.lock()[0])
        .expect("the report steer is pending");
    let trigger = steer.report_trigger.as_ref().unwrap().clone();
    assert_eq!(trigger.boundary, ReportTriggerBoundary::Steer);
    assert_eq!(trigger.kind, ReportTriggerKind::Blocker);
    record_agent_steer(
        &backend.task_state,
        &backend.task_store,
        supervisor,
        &steer.prompt,
        employee_id,
        true,
        Some(trigger),
        steer.queued_id,
    );

    let state = backend.task_state.lock();
    let session = state
        .sessions
        .iter()
        .find(|session| session.id == supervisor)
        .unwrap();
    let report = session
        .messages
        .iter()
        .find(|message| message.report_trigger.is_some())
        .expect("the accepted steer records its trigger");
    assert!(report.hidden);
    assert_eq!(
        report.report_trigger.as_ref().unwrap().boundary,
        ReportTriggerBoundary::Steer
    );
    let _ = std::fs::remove_dir_all(root);
}

/// Employee reports wait for the entire source turn, even if the boss
/// queue drains or the source parks between chunks. Rapid updates keep
/// their individual snapshots and order through the durable queue.
#[test]
fn employee_updates_wait_for_the_complete_source_turn() {
    for busy_supervisor in [false, true] {
        let root = std::env::temp_dir().join(format!("boss-stream-{}", Uuid::new_v4()));
        let (backend, supervisor, employee_id, parent, _child) = employee_finish_fixture(&root);
        let events = EventSink::detached();
        if busy_supervisor {
            backend
                .agent
                .note_driver_event(supervisor, &DriverEvent::TurnStarted);
        }
        backend
            .agent
            .note_driver_event(employee_id, &DriverEvent::TurnStarted);
        record_boss_event(
            &backend.task_state,
            &backend.task_store,
            employee_id,
            &DriverEvent::TurnStarted,
        )
        .unwrap();
        record_boss_event(
            &backend.task_state,
            &backend.task_store,
            employee_id,
            &DriverEvent::TextDelta("long report beginning".into()),
        )
        .unwrap();
        for message in ["first update", "second update"] {
            backend
                .handle_boss_operation(
                    Some(employee_id),
                    waku_protocol::boss::BossOperation::ReportBlocker {
                        message: message.into(),
                    },
                    &events,
                )
                .unwrap();
        }
        backend
            .agent
            .note_driver_event(employee_id, &DriverEvent::TurnParked);
        backend.run_summon_scheduler();
        assert!(parent.prompts.lock().is_empty());
        assert!(parent.steers.lock().is_empty());
        let session = backend
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|session| session.id == supervisor)
            .unwrap()
            .clone();
        assert_eq!(session.queued_messages.len(), 2);
        assert!(session.queued_messages[0].content.contains("first update"));
        assert!(session.queued_messages[1].content.contains("second update"));
        let finished = DriverEvent::TurnFinished {
            success: true,
            summary: None,
            summary_i18n: None,
        };
        record_boss_event(
            &backend.task_state,
            &backend.task_store,
            employee_id,
            &DriverEvent::TextDelta(" and final report text".into()),
        )
        .unwrap();
        record_boss_event(
            &backend.task_state,
            &backend.task_store,
            employee_id,
            &finished,
        )
        .unwrap();
        backend.agent.note_driver_event(employee_id, &finished);
        backend.run_summon_scheduler();
        backend.run_summon_scheduler();
        assert!(parent.steers.lock().is_empty());
        if busy_supervisor {
            assert!(parent.prompts.lock().is_empty());
            backend.agent.note_driver_event(supervisor, &finished);
            backend.run_summon_scheduler();
        }
        assert_eq!(parent.prompts.lock().len(), 1);
        record_boss_event(
            &backend.task_state,
            &backend.task_store,
            supervisor,
            &finished,
        )
        .unwrap();
        backend.agent.note_driver_event(supervisor, &finished);
        backend.run_summon_scheduler();
        backend.run_summon_scheduler();
        let prompts = parent.prompts.lock();
        assert_eq!(prompts.len(), 2);
        assert!(prompts[0].contains("first update"));
        assert!(prompts[1].contains("second update"));
        assert!(!backend.agent.has_queued(supervisor));
        let state = backend.task_state.lock();
        let source = state
            .sessions
            .iter()
            .find(|session| session.id == employee_id)
            .unwrap();
        assert!(
            source
                .messages
                .last()
                .unwrap()
                .content
                .ends_with("and final report text")
        );
        drop(state);
        let _ = std::fs::remove_dir_all(root);
    }
}

/// Settlement before the client drains a user follow-up must not wake
/// Boss with a report. Durable recovery keeps hidden reports ordered once.
#[test]
fn boss_notifications_yield_to_user_prompts_and_recover_in_order() {
    let root = std::env::temp_dir().join(format!("boss-priority-{}", Uuid::new_v4()));
    let (backend, supervisor, employee, parent, _child) = employee_finish_fixture(&root);
    let events = EventSink::detached();
    let finished = DriverEvent::TurnFinished {
        success: true,
        summary: None,
        summary_i18n: None,
    };
    backend
        .agent
        .note_driver_event(supervisor, &DriverEvent::TurnStarted);
    // Both urgent causes park during an open Boss turn, including a parked turn.
    for (kind, text) in [
        (
            crate::model::ReportTriggerKind::Blocker,
            "first notification",
        ),
        (
            crate::model::ReportTriggerKind::Interrupted,
            "second notification",
        ),
    ] {
        let trigger =
            crate::model::ReportTrigger::new(&backend.boss.employee(employee).unwrap(), kind);
        backend
            .deliver_employee_report(supervisor, text.into(), employee, Some(trigger), &events)
            .unwrap();
    }
    backend
        .agent
        .note_driver_event(supervisor, &DriverEvent::TurnParked);
    backend.run_summon_scheduler();
    assert!(parent.prompts.lock().is_empty());
    assert!(parent.steers.lock().is_empty());
    let user = crate::model::QueuedMessage::new("user follow-up");
    {
        let mut state = backend.task_state.lock();
        state
            .sessions
            .iter_mut()
            .find(|s| s.id == supervisor)
            .unwrap()
            .queued_messages
            .push(user.clone());
        state.mark_session_dirty(supervisor);
        backend.task_store.save(&mut state).unwrap();
    }
    backend.agent.note_driver_event(supervisor, &finished);
    let driver = DriverHandle::from_control(parent.clone());
    // The normal settlement drain and scheduler both yield to the user.
    backend
        .drain_agent_queue(supervisor, &driver, &events)
        .unwrap();
    backend.run_summon_scheduler();
    assert!(parent.prompts.lock().is_empty());
    let stale = backend.agent.pop_queued(supervisor).unwrap();
    backend.agent.requeue_front(supervisor, stale.clone());
    // Simulate restart: lose memory and reload the persisted session mirror.
    backend.agent.clear_session(supervisor);
    *backend.task_state.lock() = backend.task_store.load().unwrap();
    backend.run_summon_scheduler();
    assert!(parent.prompts.lock().is_empty());
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|s| s.id == supervisor)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        session.queued_messages.retain(|q| q.id != user.id);
        session.begin_turn("user follow-up");
        state.mark_session_dirty(supervisor);
        backend.task_store.save(&mut state).unwrap();
    }
    backend
        .agent
        .note_driver_event(supervisor, &DriverEvent::TurnStarted);
    backend.run_summon_scheduler();
    assert!(parent.prompts.lock().is_empty());
    for expected in ["first notification", "second notification"] {
        record_boss_event(
            &backend.task_state,
            &backend.task_store,
            supervisor,
            &finished,
        )
        .unwrap();
        backend.agent.note_driver_event(supervisor, &finished);
        backend.run_summon_scheduler();
        backend.run_summon_scheduler();
        assert!(parent.prompts.lock().last().unwrap().contains(expected));
    }
    // A second drain that already popped this id cannot deliver it twice.
    record_boss_event(
        &backend.task_state,
        &backend.task_store,
        supervisor,
        &finished,
    )
    .unwrap();
    backend.agent.note_driver_event(supervisor, &finished);
    backend.agent.enqueue(supervisor, stale);
    backend
        .drain_agent_queue(supervisor, &driver, &events)
        .unwrap();
    assert_eq!(parent.prompts.lock().len(), 2);
    assert!(parent.steers.lock().is_empty());
    assert!(!backend.agent.has_queued(supervisor));
    let mut state = backend.task_state.lock();
    let session = state
        .sessions
        .iter_mut()
        .find(|s| s.id == supervisor)
        .unwrap();
    backend.task_store.hydrate(session).unwrap();
    assert!(session.queued_messages.is_empty());
    let reports: Vec<_> = session
        .messages
        .iter()
        .filter(|m| m.report_trigger.is_some())
        .collect();
    assert_eq!(reports.len(), 2);
    assert!(
        reports
            .iter()
            .all(|m| m.hidden && m.sent_by_task == Some(employee))
    );
    assert_ne!(reports[0].id, reports[1].id);
    drop(state);
    let _ = std::fs::remove_dir_all(root);
}

/// A user stop on the Boss chat holds queued employee reports: neither the
/// settle's queue drain nor the scheduler may deliver them into an
/// immediate resume. The next user turn releases the hold and drains in
/// order.
#[test]
fn a_user_stop_holds_boss_reports_until_the_next_user_turn() {
    let root = std::env::temp_dir().join(format!("boss-stop-hold-{}", Uuid::new_v4()));
    let (backend, supervisor, employee, parent, _child) = employee_finish_fixture(&root);
    let events = EventSink::detached();
    let driver = DriverHandle::from_control(parent.clone());
    // The report parks behind the Boss's open turn.
    backend
        .agent
        .note_driver_event(supervisor, &DriverEvent::TurnStarted);
    let trigger = crate::model::ReportTrigger::new(
        &backend.boss.employee(employee).unwrap(),
        crate::model::ReportTriggerKind::Blocker,
    );
    backend
        .deliver_employee_report(
            supervisor,
            "blocked on input".into(),
            employee,
            Some(trigger),
            &events,
        )
        .unwrap();
    assert!(backend.agent.has_queued(supervisor));
    // The user's stop marks the hold before the interrupted settle lands.
    backend.agent.note_user_stop(supervisor);
    let stopped = DriverEvent::TurnFinished {
        success: false,
        summary: None,
        summary_i18n: None,
    };
    record_boss_event(
        &backend.task_state,
        &backend.task_store,
        supervisor,
        &stopped,
    )
    .unwrap();
    backend.agent.note_driver_event(supervisor, &stopped);
    backend
        .drain_agent_queue(supervisor, &driver, &events)
        .unwrap();
    backend.run_summon_scheduler();
    backend.run_summon_scheduler();
    assert!(parent.prompts.lock().is_empty());
    assert!(parent.steers.lock().is_empty());
    assert!(backend.agent.has_queued(supervisor));
    // A report arriving while the Boss is held parks rather than waking it.
    backend
        .deliver_employee_report(supervisor, "finished".into(), employee, None, &events)
        .unwrap();
    backend.run_summon_scheduler();
    assert!(parent.prompts.lock().is_empty());
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == supervisor)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        assert_eq!(session.queued_messages.len(), 2);
    }
    // The user's next prompt releases the hold; the reports stay parked
    // behind the turn it opens, and each settle drains the next in order.
    backend.agent.clear_user_stop(supervisor);
    backend
        .agent
        .note_driver_event(supervisor, &DriverEvent::TurnStarted);
    backend.run_summon_scheduler();
    assert!(parent.prompts.lock().is_empty());
    let finished = DriverEvent::TurnFinished {
        success: true,
        summary: None,
        summary_i18n: None,
    };
    for expected in ["blocked on input", "finished"] {
        record_boss_event(
            &backend.task_state,
            &backend.task_store,
            supervisor,
            &finished,
        )
        .unwrap();
        backend.agent.note_driver_event(supervisor, &finished);
        backend.run_summon_scheduler();
        assert!(parent.prompts.lock().last().unwrap().contains(expected));
    }
    assert!(parent.steers.lock().is_empty());
    assert!(!backend.agent.has_queued(supervisor));
    let _ = std::fs::remove_dir_all(root);
}

/// A report parked behind a busy supervisor keeps its trigger through
/// the durable mirror — a restart rehydrates the queue with the wake
/// record intact.
#[test]
fn a_parked_report_keeps_its_trigger_through_the_mirror() {
    let root = std::env::temp_dir().join(format!("boss-mirror-{}", Uuid::new_v4()));
    let (backend, supervisor, employee_id, _parent, _child) = employee_finish_fixture(&root);
    backend
        .boss
        .set_employee_goal(employee_id, waku_protocol::boss::EmployeeGoal::Errand)
        .unwrap();
    backend
        .agent
        .note_driver_event(supervisor, &DriverEvent::TurnStarted);
    backend
        .finish_boss_employee(
            employee_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    assert!(backend.agent.has_queued(supervisor));

    let state = backend.task_state.lock();
    let session = state
        .sessions
        .iter()
        .find(|session| session.id == supervisor)
        .unwrap();
    let mirrored = session
        .queued_messages
        .iter()
        .find(|queued| queued.report_trigger.is_some())
        .expect("the parked mirror keeps the trigger");
    let queued_id = mirrored.id;
    let event_id = mirrored.report_trigger.as_ref().unwrap().event_id;
    drop(state);

    // The rehydrated queue entry carries the same record forward.
    rehydrate_agent_queue(
        &backend.agent,
        &backend.task_state,
        &backend.task_store,
        supervisor,
    );
    let entry = backend.agent.pop_queued(supervisor).unwrap();
    let trigger = entry.report_trigger.expect("rehydrated trigger");
    assert_eq!(trigger.event_id, event_id);
    assert_eq!(event_id, queued_id);
    let _ = std::fs::remove_dir_all(root);
}

/// A steered report parks its mirror until the provider's echo, so two
/// failures must not repeat it: a concurrent drain that re-seeds the chip
/// before the pending steer lands folds onto the in-flight steer instead
/// of steering the provider twice, and a restart that loses the steer
/// bookkeeping while the chip survives dedupes the redelivery on the
/// trigger's durable event id rather than opening a second report turn.
#[test]
fn a_steered_report_delivers_once_through_mirror_and_restart() {
    let root = std::env::temp_dir().join(format!("boss-steer-dedup-{}", Uuid::new_v4()));
    let (backend, supervisor, employee, parent, _child) = employee_finish_fixture(&root);
    detach_boss_session(&backend, supervisor);
    let events = EventSink::detached();
    let driver = DriverHandle::from_control(parent.clone());
    // The supervisor's parked turn accepts the report as a steer.
    backend
        .agent
        .note_driver_event(supervisor, &DriverEvent::TurnStarted);
    backend
        .agent
        .note_driver_event(supervisor, &DriverEvent::TurnParked);
    // The source's open turn holds the report in the durable queue.
    backend
        .agent
        .note_driver_event(employee, &DriverEvent::TurnStarted);
    let trigger = crate::model::ReportTrigger::new(
        &backend.boss.employee(employee).unwrap(),
        crate::model::ReportTriggerKind::Blocker,
    );
    backend
        .deliver_employee_report(
            supervisor,
            "blocked on input".into(),
            employee,
            Some(trigger),
            &events,
        )
        .unwrap();
    assert!(backend.agent.has_queued(supervisor));
    let finished = DriverEvent::TurnFinished {
        success: true,
        summary: None,
        summary_i18n: None,
    };
    backend.agent.note_driver_event(employee, &finished);
    // Drain A pops the queued entry; before its pending steer records,
    // drain B re-seeds the still-mirrored chip — the race this regression
    // reproduces.
    let entry = backend.agent.pop_queued(supervisor).unwrap();
    backend.agent.enqueue(supervisor, entry.clone());
    deliver_agent_prompt(
        supervisor,
        &driver,
        entry,
        &events,
        &backend.agent,
        &backend.auto_prompts,
        &backend.task_state,
        &backend.task_store,
        &backend.boss,
        &backend.automations,
        &[supervisor],
    )
    .unwrap();
    assert_eq!(parent.steers.lock().len(), 1);
    // Drain B's copy folds onto the in-flight steer — one provider steer.
    backend
        .drain_agent_queue(supervisor, &driver, &events)
        .unwrap();
    assert_eq!(parent.steers.lock().len(), 1);
    let steer = backend
        .agent
        .take_pending_steer(supervisor, &parent.steers.lock()[0])
        .expect("the report steer is pending");
    let event_id = steer.report_trigger.as_ref().unwrap().event_id;
    record_agent_steer(
        &backend.task_state,
        &backend.task_store,
        supervisor,
        &steer.prompt,
        employee,
        true,
        steer.report_trigger.clone(),
        steer.queued_id,
    );
    // Restart between the echo's transcript write and the chip's unmirror:
    // the parked entry survives while the in-memory steer bookkeeping dies.
    backend.agent.clear_session(supervisor);
    *backend.task_state.lock() = backend.task_store.load().unwrap();
    backend
        .drain_agent_queue(supervisor, &driver, &events)
        .unwrap();
    backend.run_summon_scheduler();
    assert!(parent.prompts.lock().is_empty());
    assert_eq!(parent.steers.lock().len(), 1);
    let mut state = backend.task_state.lock();
    let session = state
        .sessions
        .iter_mut()
        .find(|session| session.id == supervisor)
        .unwrap();
    backend.task_store.hydrate(session).unwrap();
    assert!(session.queued_messages.is_empty());
    let rows = session
        .messages
        .iter()
        .filter(|message| {
            message
                .report_trigger
                .as_ref()
                .is_some_and(|trigger| trigger.event_id == event_id)
        })
        .count();
    assert_eq!(rows, 1);
    drop(state);
    let _ = std::fs::remove_dir_all(root);
}

/// Approved plan work reports even when a clean goal would otherwise be silent.
#[test]
fn a_plan_goal_finish_wakes_the_idle_boss_once_with_the_queue() {
    let root = std::env::temp_dir().join(format!("boss-plan-wake-{}", Uuid::new_v4()));
    let (backend, _supervisor, employee_id, parent, _child) = employee_finish_fixture(&root);
    let plan = boss_plan("plans/chain.md", &["Build", "Verify"]);
    let plan_id = plan.id;
    let item_id = plan.items[0].id;
    backend.boss.add_plan(plan.clone()).unwrap();
    backend
        .boss
        .finalize_plan(
            &plan.plan_file,
            None,
            1,
            &review_plan_fixture(&backend, &plan.plan_file),
        )
        .unwrap();
    backend
        .boss
        .set_employee_plan(
            employee_id,
            Some(Some(plan_id.to_string())),
            Some(Some(item_id)),
        )
        .unwrap();
    for _ in 0..2 {
        backend
            .finish_boss_employee(
                employee_id,
                false,
                waku_protocol::boss::EmployeeSettle::TurnFinished,
            )
            .unwrap();
    }
    let prompts = parent.prompts.lock();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("Approved plan continuation:"));
    assert!(prompts[0].contains("plans/chain.md"));
    assert!(prompts[0].contains("Verify"));
    assert!(prompts[0].contains("\"nextDispatchableItemId\":null"));
    assert!(prompts[0].contains("Tests passed"));
    assert_eq!(
        backend.boss.document().planning[0].items[0].state,
        waku_protocol::boss::PlanItemState::ToDo
    );
    drop(prompts);
    let _ = std::fs::remove_dir_all(root);
}

/// The kind fixed at summon — not any persona grant — is what makes a
/// clean finish report: the same fixture, tagged `errand` instead of
/// `goal`, delivers its transcript index to the supervisor.
#[test]
fn an_errand_employee_finish_delivers_the_index() {
    let root = std::env::temp_dir().join(format!("boss-errand-{}", Uuid::new_v4()));
    let (backend, _supervisor, employee_id, parent_capture, _child) =
        employee_finish_fixture(&root);
    backend
        .boss
        .set_employee_goal(employee_id, waku_protocol::boss::EmployeeGoal::Errand)
        .unwrap();
    backend
        .finish_boss_employee(
            employee_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    let prompts = parent_capture.prompts.lock();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains(&employee_id.to_string()));
    assert!(!prompts[0].contains("It flagged a blocker:"));
    let _ = std::fs::remove_dir_all(root);
}

/// A supervisor stop is an intentional interruption: the record expires
/// cancelled and resumable, the turn never reads failed, and the
/// supervisor hears nothing — it ordered the stop itself.
#[test]
fn a_supervisor_stop_expires_silently_without_failing_the_turn() {
    use waku_protocol::boss::{BossOperation, EmployeeControl, ExpiryCause};
    let root = std::env::temp_dir().join(format!("boss-running-stop-{}", Uuid::new_v4()));
    let (backend, supervisor, employee_id, parent_capture, _child) = employee_finish_fixture(&root);
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == employee_id)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        session.begin_turn("running when the supervisor stopped it");
        backend.task_store.save(&mut state).unwrap();
    }
    backend
        .handle_boss_operation(
            Some(supervisor),
            BossOperation::Control {
                session_id: employee_id,
                action: EmployeeControl::Stop,
            },
            &EventSink::detached(),
        )
        .unwrap();
    let employee = backend.boss.employee(employee_id).unwrap();
    assert!(employee.cancelled);
    assert_eq!(
        employee.expiry.as_ref().unwrap().cause,
        ExpiryCause::Stopped
    );
    assert!(employee.expiry.as_ref().unwrap().resumable);
    assert!(parent_capture.prompts.lock().is_empty());
    assert!(parent_capture.steers.lock().is_empty());
    let state = backend.task_state.lock();
    let session = state
        .sessions
        .iter()
        .find(|session| session.id == employee_id)
        .unwrap();
    assert_eq!(session.status, SessionStatus::Idle);
    assert_eq!(
        session.turns.last().unwrap().status,
        TurnStatus::Interrupted
    );
    drop(state);
    let _ = std::fs::remove_dir_all(root);
}

/// `reportBlocker` is the employee's mid-job attention channel: it
/// steers into the supervisor's open turn when the runtime can take
/// one, flags the record so the finish still reports, and refuses
/// callers that are not live employees.
#[test]
fn report_blocker_interrupts_the_supervisor_and_marks_the_finish() {
    use waku_protocol::boss::BossOperation;
    let root = std::env::temp_dir().join(format!("boss-blocker-{}", Uuid::new_v4()));
    let (backend, supervisor, employee_id, parent_capture, _child) = employee_finish_fixture(&root);
    let decoy = detach_boss_session(&backend, supervisor);
    let stranger = Uuid::new_v4();
    assert!(
        backend
            .handle_boss_operation(
                Some(stranger),
                BossOperation::ReportBlocker {
                    message: "intruder".into(),
                },
                &EventSink::detached(),
            )
            .is_err()
    );
    backend
        .agent
        .note_driver_event(supervisor, &DriverEvent::TurnStarted);
    backend
        .handle_boss_operation(
            Some(employee_id),
            BossOperation::ReportBlocker {
                message: "build is red".into(),
            },
            &EventSink::detached(),
        )
        .unwrap();
    assert_eq!(
        backend
            .boss
            .employee(employee_id)
            .unwrap()
            .blocker
            .as_deref(),
        Some("build is red")
    );
    let steers = parent_capture.steers.lock().clone();
    assert_eq!(steers.len(), 1);
    assert!(steers[0].contains("build is red"));
    // The flag survives to the finish, which reports instead of expiring
    // silently — here it parks behind the open turn as a queued prompt.
    backend
        .finish_boss_employee(
            employee_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    assert!(parent_capture.prompts.lock().is_empty());
    assert!(backend.agent.has_queued(supervisor));
    let finish = backend.agent.pop_queued(supervisor).unwrap();
    assert!(finish.prompt.contains("It flagged a blocker."));
    assert!(!finish.prompt.contains("build is red"));
    assert!(finish.prompt.contains("Its transcript index follows."));
    // And only an employee may flag: the boss itself cannot.
    assert!(
        backend
            .handle_boss_operation(
                Some(decoy),
                BossOperation::ReportBlocker {
                    message: "self".into(),
                },
                &EventSink::detached(),
            )
            .is_err()
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_reported_blocker_is_not_quoted_again_at_expiry() {
    use waku_protocol::boss::{BossOperation, EmployeeSettle};
    for (queued, final_blocker, repeated) in [
        (false, "build is red", true),
        (false, " BUILD   is red. ", true),
        (true, "build is red", true),
        (false, "release needs approval", false),
    ] {
        let root = std::env::temp_dir().join(format!("boss-blocker-dedupe-{}", Uuid::new_v4()));
        let (backend, supervisor, employee, parent, _child) = employee_finish_fixture(&root);
        if queued {
            // A streaming employee's report parks durably until its turn settles.
            backend
                .agent
                .note_driver_event(employee, &DriverEvent::TurnStarted);
        }
        backend
            .handle_boss_operation(
                Some(employee),
                BossOperation::ReportBlocker {
                    message: "build is red".into(),
                },
                &EventSink::detached(),
            )
            .unwrap();
        if queued {
            assert!(parent.prompts.lock().is_empty());
            assert!(backend.agent.has_queued(supervisor));
        } else {
            assert_eq!(parent.prompts.lock().len(), 1);
        }
        backend
            .boss
            .set_employee_blocker(employee, final_blocker.into())
            .unwrap();
        // Force the finish path to consult the durable delivery record rather
        // than relying on loaded transcript messages (as after a restart).
        {
            let mut state = backend.task_state.lock();
            let session = state
                .sessions
                .iter_mut()
                .find(|session| session.id == supervisor)
                .unwrap();
            session.messages.clear();
            session.queued_messages.clear();
            session.detail_loaded = false;
        }
        backend
            .finish_boss_employee(employee, false, EmployeeSettle::TurnFinished)
            .unwrap();
        let state = backend.task_state.lock();
        let session = state
            .sessions
            .iter()
            .find(|session| session.id == supervisor)
            .unwrap();
        let finish = session
            .messages
            .iter()
            .map(|message| message.content.as_str())
            .chain(
                session
                    .queued_messages
                    .iter()
                    .map(|message| message.content.as_str()),
            )
            .find(|content| content.contains("has finished and expired"))
            .expect("expiry still reports its transcript index");
        assert!(finish.contains("Its transcript index follows."));
        if repeated {
            assert!(finish.contains("It flagged a blocker."), "{finish}");
            assert!(!finish.contains("build is red"), "{finish}");
            assert!(!finish.contains("It flagged a blocker:"), "{finish}");
        } else {
            assert!(
                finish.contains("It flagged a blocker: release needs approval"),
                "{finish}"
            );
        }
        drop(state);
        let _ = std::fs::remove_dir_all(root);
    }
}

/// An expiring employee must tell attached clients its runtime ended —
/// `end_session_runtime` alone strands their driver handle, and a stale
/// handle pins the sidebar's last-known status: the dead employee keeps
/// showing working forever.
#[test]
fn an_expiring_employee_notifies_attached_clients() {
    let root = std::env::temp_dir().join(format!("boss-expire-notify-{}", Uuid::new_v4()));
    let (backend, supervisor) = surface_test_backend(&root);
    backend.boss.set_session_id(supervisor).unwrap();
    let persona = backend.boss.document().personas[0].id;
    let employee = backend
        .boss
        .prepare_employee(
            supervisor,
            Some(persona),
            "Release checks".into(),
            None,
            false,
            waku_protocol::boss::EmployeeGoal::Goal,
            None,
        )
        .unwrap();
    let employee_id = employee.session_id;
    backend.boss.add_employee(employee).unwrap();
    {
        let mut state = backend.task_state.lock();
        let mut child = AgentSession::new(state.sessions[0].project_id, ProviderKind::Codex);
        child.id = employee_id;
        state.push_session(child);
        backend.task_store.save(&mut state).unwrap();
    }
    let parent_capture = Arc::new(CaptureDriver::default());
    let child_capture = Arc::new(CaptureDriver::default());
    let employee_runtime = Uuid::new_v4();
    for (id, capture, runtime_id) in [
        (supervisor, parent_capture, Uuid::new_v4()),
        (employee_id, child_capture, employee_runtime),
    ] {
        backend.sessions.lock().insert(
            id,
            RuntimeEntry {
                mode: Default::default(),
                _admission: None,
                plan_gate: None,
                runtime_id,
                driver: DriverHandle::from_control(capture),
                stable: None,
                last_active: std::time::Instant::now(),
                resumable: false,
                computer_use_available: false,
                provider: ProviderKind::Codex,
                cwd: root.clone(),
            },
        );
    }
    // The detached sink stands in for `serve`'s hub: the employee's
    // runtime registers on it and the tap plays an attached client.
    let source = EventSink::detached();
    let tapped = source.tapped_events();
    *backend.event_source.lock() = source.begin_session_runtime(employee_id, employee_runtime);
    backend
        .finish_boss_employee(
            employee_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    match tapped.try_recv() {
        Ok(crate::ServerMessage::Event(event)) => {
            assert_eq!(event.session_id, employee_id);
            assert_eq!(event.runtime_id, employee_runtime);
            assert_eq!(event.event.kind, "processExited");
        }
        other => panic!("expected the runtime-ended event, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(root);
}

/// An acquire parks its caller in the broker wait; the human-facing boss
/// hands waits to employees instead, so the daemon refuses and redirects.
#[test]
fn the_boss_delegates_resource_acquires_to_employees() {
    let root = std::env::temp_dir().join(format!("boss-resources-{}", Uuid::new_v4()));
    let (backend, boss) = surface_test_backend(&root);
    backend.boss.set_session_id(boss).unwrap();
    let error = backend
        .handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id: boss,
                runtime_id: Uuid::nil(),
                command: Command::AgentResources {
                    operation: waku_protocol::resources::ResourceOperation::Acquire {
                        resources: Default::default(),
                        purpose: "wait for a device".into(),
                        holder_pid: 1,
                        wait_seconds: 600,
                        parent: None,
                    },
                },
            },
            EventSink::detached(),
            Some(boss),
        )
        .unwrap_err();
    assert!(
        error.to_string().contains("summon an employee"),
        "boss acquire should redirect to delegation: {error:#}"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn turn_resources_reuse_capacity_and_release_it_on_settlement() {
    use waku_protocol::resources::{ResourceOperation, ResourceSet};

    let root = std::env::temp_dir().join(format!("turn-resources-{}", Uuid::new_v4()));
    let (backend, task) = surface_test_backend(&root);
    *backend.broker_root.lock() = Some(root.join("broker"));
    let broker = backend.resource_broker().unwrap();
    let _token = backend.agent.mint(task);
    // SAFETY: getppid reads the test process's live parent PID.
    let holder_pid = unsafe { libc::getppid() } as u32;
    let acquire = || ResourceOperation::Acquire {
        resources: ResourceSet {
            native_builds: 1,
            ..Default::default()
        },
        purpose: "test turn resources".into(),
        holder_pid,
        wait_seconds: 30,
        parent: None,
    };
    let request = |operation| {
        let response = backend
            .handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id: task,
                    runtime_id: Uuid::nil(),
                    command: Command::AgentResources { operation },
                },
                EventSink::detached(),
                Some(task),
            )
            .unwrap();
        let ResponsePayload::AgentResources { status } = response else {
            panic!("unexpected response: {response:?}");
        };
        status
    };
    for settlement in [
        DriverEvent::TurnFinished {
            success: true,
            summary: None,
            summary_i18n: None,
        },
        DriverEvent::TurnCancelled,
        DriverEvent::ProcessExited,
    ] {
        backend
            .agent
            .note_driver_event(task, &DriverEvent::TurnStarted);
        let acquired = request(acquire());
        let id = acquired.request_id.unwrap();
        assert!(
            acquired
                .reservations
                .iter()
                .any(|r| r.id == id && r.turn_id.is_some() && r.granted_at.is_some())
        );
        request(ResourceOperation::Finish { id, holder_pid });

        backend
            .agent
            .note_driver_event(task, &DriverEvent::TurnParked);
        let reused = request(acquire());
        assert_eq!(reused.request_id, Some(id));
        assert!(!reused.borrowed);
        request(ResourceOperation::Finish { id, holder_pid });

        let rival = Uuid::new_v4();
        let waiting = broker.operate(rival, acquire()).unwrap();
        let rival_id = waiting.request_id.unwrap();
        assert!(
            waiting
                .reservations
                .iter()
                .any(|r| r.id == rival_id && r.granted_at.is_none())
        );
        backend.agent.note_driver_event(task, &settlement);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let status = broker
                .operate(rival, ResourceOperation::Status { id: Some(rival_id) })
                .unwrap();
            if status
                .reservations
                .iter()
                .any(|r| r.id == rival_id && r.granted_at.is_some())
            {
                assert!(!status.reservations.iter().any(|r| r.id == id));
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "turn reservation did not release"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        broker
            .operate(rival, ResourceOperation::Release { id: rival_id })
            .unwrap();
        if matches!(settlement, DriverEvent::TurnCancelled) {
            // Stop precedes the provider's final settlement.
            backend.agent.note_driver_event(
                task,
                &DriverEvent::TurnFinished {
                    success: false,
                    summary: None,
                    summary_i18n: None,
                },
            );
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_supervisor_prompt_resurrects_an_expired_employee() {
    use waku_protocol::boss::{BossOperation, EmployeeControl};
    let root = std::env::temp_dir().join(format!("boss-revive-{}", Uuid::new_v4()));
    let (backend, supervisor) = surface_test_backend(&root);
    backend.boss.set_session_id(supervisor).unwrap();
    let persona = backend.boss.document().personas[0].id;
    let employee = backend
        .boss
        .prepare_employee(
            supervisor,
            Some(persona),
            "Release checks".into(),
            None,
            false,
            waku_protocol::boss::EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    let employee_id = employee.session_id;
    let employee_name = employee.identity.name.clone();
    backend.boss.add_employee(employee).unwrap();
    {
        let mut state = backend.task_state.lock();
        let mut child = AgentSession::new(state.sessions[0].project_id, ProviderKind::Codex);
        child.id = employee_id;
        child.begin_turn("Original assignment");
        child.push_message(crate::model::MessageRole::Assistant, "Original findings");
        child.finish_active_turn(TurnStatus::Completed);
        state.push_session(child);
        backend.task_store.save(&mut state).unwrap();
    }
    let parent_capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        supervisor,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(parent_capture),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.clone(),
        },
    );
    backend
        .finish_boss_employee(
            employee_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    assert!(backend.boss.employee(employee_id).unwrap().expired());
    // The expiry pass dropped the employee's runtime; a resurrected
    // prompt cold-starts one in production — a control driver stands
    // in for it here.
    let capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        employee_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(capture.clone()),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.clone(),
        },
    );
    backend
        .handle_boss_operation(
            Some(supervisor),
            BossOperation::Control {
                session_id: employee_id,
                action: EmployeeControl::Prompt {
                    prompt: "One more check".into(),
                    delivery: Some(AgentPromptDelivery::Interrupt),
                },
            },
            &EventSink::detached(),
        )
        .unwrap();
    assert!(!backend.boss.employee(employee_id).unwrap().expired());
    assert_eq!(
        backend.boss.employee(employee_id).unwrap().identity.name,
        employee_name
    );
    assert!(
        backend
            .boss
            .employee(employee_id)
            .unwrap()
            .expired_at
            .is_none()
    );
    assert!(backend.boss.require_active(employee_id).is_ok());
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == employee_id)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        assert!(
            session
                .messages
                .iter()
                .any(|message| message.content == "Original findings")
        );
        assert!(
            session.active_turn_id().is_some(),
            "the revived prompt starts a new turn"
        );
    }
    let prompts = capture.prompts.lock();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("One more check"));
    drop(prompts);

    backend
        .finish_boss_employee(
            employee_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    backend
        .boss
        .set_employee_expired_at(employee_id, 1)
        .unwrap();
    assert_eq!(backend.boss.retire_expired(3_601).unwrap().len(), 1);
    assert!(backend.boss.employee(employee_id).is_none());
    assert!(
        backend
            .task_state
            .lock()
            .sessions
            .iter()
            .any(|session| session.id == employee_id)
    );
    let _ = std::fs::remove_dir_all(root);
}

/// A settle-triggered finish drains instead of cutting a live turn:
/// while the employee's provider turn stays open — a prompt that
/// landed between the settle event and the finish pass — the ticket
/// holds at working and the runtime survives, then the open turn's
/// own settle completes the expiry.
#[test]
fn a_settle_expiry_drains_past_an_open_turn() {
    let root = std::env::temp_dir().join(format!("boss-drain-expiry-{}", Uuid::new_v4()));
    let (backend, supervisor) = summon_test_backend(&root);
    let persona = backend.boss.document().personas[0].id;
    let employee = backend
        .boss
        .prepare_employee(
            supervisor,
            Some(persona),
            "Release checks".into(),
            None,
            false,
            waku_protocol::boss::EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    let employee_id = employee.session_id;
    backend.boss.add_employee(employee).unwrap();
    {
        let mut state = backend.task_state.lock();
        let mut child = AgentSession::new(state.sessions[0].project_id, ProviderKind::Codex);
        child.id = employee_id;
        child.begin_turn("Assignment");
        state.push_session(child);
        backend.task_store.save(&mut state).unwrap();
    }
    backend.sessions.lock().insert(
        employee_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(Arc::new(CaptureDriver::default())),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.clone(),
        },
    );
    let agent = backend.agent.clone();
    backend
        .boss
        .set_session_busy(Arc::new(move |session_id| agent.has_open_turn(session_id)));

    // The settle pass fires while the next turn is already open —
    // expiry drains rather than killing the in-flight tool call.
    backend
        .agent
        .note_driver_event(employee_id, &DriverEvent::TurnStarted);
    backend
        .finish_boss_employee(
            employee_id,
            true,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    let employee = backend.boss.employee(employee_id).unwrap();
    assert!(!employee.expired());
    assert_eq!(
        backend.boss.employee_lifecycle(employee_id),
        Some(waku_protocol::boss::EmployeeLifecycle::Working)
    );
    assert!(
        backend.sessions.lock().contains_key(&employee_id),
        "the runtime survives the deferred finish"
    );

    // The open turn settles: its own finish pass completes the expiry.
    backend.agent.note_driver_event(
        employee_id,
        &DriverEvent::TurnFinished {
            success: true,
            summary: None,
            summary_i18n: None,
        },
    );
    backend
        .finish_boss_employee(
            employee_id,
            true,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    assert!(backend.boss.employee(employee_id).unwrap().expired());
    assert!(backend.sessions.lock().get(&employee_id).is_none());
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// The sidebar drops a task from its ordinary rows on `boss_managed`,
/// not roster membership — retirement removes the roster entry, so the
/// stamp is what keeps a retired employee's task hidden. Employees a
/// pre-flag daemon summoned get stamped from the roster at startup.
#[test]
fn a_retired_employees_task_stays_boss_managed() {
    let root = std::env::temp_dir().join(format!("boss-retired-{}", Uuid::new_v4()));
    let (backend, supervisor) = surface_test_backend(&root);
    backend.boss.set_session_id(supervisor).unwrap();
    let persona = backend.boss.document().personas[0].id;
    let employee = backend
        .boss
        .prepare_employee(
            supervisor,
            Some(persona),
            "Release checks".into(),
            None,
            false,
            waku_protocol::boss::EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    let employee_id = employee.session_id;
    backend.boss.add_employee(employee).unwrap();
    {
        // A pre-flag employee task: persisted and on the roster, but
        // never stamped.
        let mut state = backend.task_state.lock();
        let mut child = AgentSession::new(state.sessions[0].project_id, ProviderKind::Codex);
        child.id = employee_id;
        // Unstarted sessions own no store row; a real employee task
        // carries its assignment's turn.
        child.begin_turn("seed");
        child.finish_active_turn(crate::model::TurnStatus::Completed);
        state.push_session(child);
        backend.task_store.save(&mut state).unwrap();
    }
    drop(backend);
    // The next daemon over the same data stamps the roster's sessions
    // while it constructs.
    let backend = WakuBackend::new(
        DaemonSettingsStore::open(root.join("settings.json")).unwrap(),
        StateStore::daemon(root.join("app.db")),
    )
    .unwrap();
    assert!(
        backend
            .task_state
            .lock()
            .sessions
            .iter()
            .any(|session| session.id == employee_id && session.boss_managed)
    );
    backend
        .boss
        .set_employee_expired_at(employee_id, 1)
        .unwrap();
    assert_eq!(backend.boss.retire_expired(3_601).unwrap().len(), 1);
    assert!(backend.boss.employee(employee_id).is_none());
    assert!(
        backend
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|session| session.id == employee_id)
            .is_some_and(|session| session.boss_managed)
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn retained_unstarted_employee_task_stays_in_catalog_after_retirement() {
    use waku_protocol::boss::EmployeeGoal;

    let root = std::env::temp_dir().join(format!("boss-retained-catalog-{}", Uuid::new_v4()));
    let (backend, supervisor) = surface_test_backend(&root);
    backend.boss.set_session_id(supervisor).unwrap();
    let employee = backend
        .boss
        .prepare_employee(
            supervisor,
            Some(backend.boss.document().personas[0].id),
            "Blocked before launch".into(),
            None,
            false,
            EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    let employee_id = employee.session_id;
    backend.boss.add_employee(employee).unwrap();
    let now = crate::model::unix_time();
    let eleven_days_ago = now - 11 * 24 * 60 * 60;
    {
        let mut state = backend.task_state.lock();
        let project = state.sessions[0].project_id;
        let mut child = AgentSession::new(project, ProviderKind::Codex);
        child.id = employee_id;
        child.boss_managed = true;
        assert!(!child.has_started());
        state.push_session(child);
        state.push_session(AgentSession::new(project, ProviderKind::Codex));
        backend.task_store.save(&mut state).unwrap();
    }
    backend
        .boss
        .set_employee_expired_at(employee_id, eleven_days_ago)
        .unwrap();
    assert_eq!(backend.boss.retire_expired(now).unwrap().len(), 1);

    let request = |command| {
        backend
            .handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id: Uuid::nil(),
                    runtime_id: Uuid::nil(),
                    command,
                },
                EventSink::detached(),
                None,
            )
            .unwrap()
    };
    let ResponsePayload::TaskState { sessions, .. } = request(Command::LoadTaskState) else {
        panic!("expected catalog");
    };
    assert!(sessions.iter().any(|session| session.id == employee_id));
    assert!(
        sessions
            .iter()
            .all(|session| { session.id == employee_id || session.id == supervisor })
    );
    let ResponsePayload::Session {
        session: Some(session),
    } = request(Command::HydrateSession {
        session_id: employee_id,
    })
    else {
        panic!("expected retained employee detail");
    };
    assert_eq!(session.id, employee_id);
    assert!(!session.has_started());
    drop(backend);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "set GODDARD_TEST_AGENT_CLI to the built goddard-agent executable"]
fn boss_creates_a_normal_worktree_task_through_the_cli() {
    struct FixtureRoot(PathBuf);
    impl Drop for FixtureRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let root = FixtureRoot(std::env::temp_dir().join(format!("boss-create-{}", Uuid::new_v4())));
    let (mut backend, boss) = surface_test_backend(&root.0);
    backend.boss.set_session_id(boss).unwrap();
    runtime_generation_configure_launch(&mut backend, &root.0);
    let mut settings = backend.settings.get();
    settings.agent_tools_enabled = true;
    backend.settings.replace(settings).unwrap();
    let capture = Arc::new(CaptureDriver::default());
    let driver_capture = capture.clone();
    backend.runtime_test_start = Some(Arc::new(move |_, _, _| {
        Ok(DriverHandle::from_control(driver_capture.clone()))
    }));

    let repo = root.0.join("repo");
    let git = |cwd: &Path, args: &[&str]| {
        let output = crate::command_env::search_path_command("git")
            .current_dir(cwd)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    git(&repo, &["init", "-b", "dev"]);
    git(
        &repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "Local dev base",
        ],
    );
    git(&repo, &["checkout", "-b", "other"]);
    git(
        &repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "Different checkout head",
        ],
    );

    let token = backend.agent.mint(boss);
    let backend = Arc::new(backend);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let server_shutdown = shutdown.clone();
    let server_backend = backend.clone();
    let server = std::thread::spawn(move || {
        crate::server::serve(
            listener,
            "test-desktop-token".into(),
            server_backend,
            server_shutdown,
            crate::server::ServerOptions::default(),
        )
        .unwrap()
    });

    let output = std::process::Command::new(std::env::var_os("GODDARD_TEST_AGENT_CLI").unwrap())
        .env_remove(waku_protocol::RUNTIME_INGRESS_ENV)
        .env("GODDARD_DAEMON_ADDRESS", address.to_string())
        .env("GODDARD_AGENT_TOKEN", token)
        .env("GODDARD_TASK_ID", boss.to_string())
        .args([
            "create",
            "--output",
            "json",
            "--project",
            repo.to_str().unwrap(),
            "--workspace",
            "worktree",
            "--base-branch",
            "dev",
            "--provider",
            "codex",
            "--model",
            "gpt-6.1-sol",
            "--effort",
            "medium",
            "--text",
            "Fixture prompt",
        ])
        .output();
    shutdown.store(true, std::sync::atomic::Ordering::Release);
    server.join().unwrap();
    let output = output.unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let created: Value = serde_json::from_slice(&output.stdout).unwrap();
    let id: Uuid = created["task_id"].as_str().unwrap().parse().unwrap();
    let mut state = backend.task_state.lock();
    let task = state.session_mut(id).unwrap();
    backend.task_store.hydrate(task).unwrap();
    assert!(!task.boss_managed);
    assert!(!backend.boss.is_managed(id));
    assert_eq!(task.provider, ProviderKind::Codex);
    assert_eq!(task.model.as_deref(), Some("gpt-6.1-sol"));
    assert_eq!(task.reasoning_effort.as_deref(), Some("medium"));
    let SessionWorkspace::Worktree {
        path, base_branch, ..
    } = &task.workspace
    else {
        panic!("expected a worktree task");
    };
    assert_eq!(base_branch.as_deref(), Some("dev"));
    assert_ne!(
        git(&repo, &["rev-parse", "HEAD"]),
        git(path, &["rev-parse", "HEAD"])
    );
    assert_eq!(
        git(&repo, &["rev-parse", "dev"]),
        git(path, &["rev-parse", "HEAD"])
    );
    assert!(
        capture
            .prompts
            .lock()
            .iter()
            .any(|prompt| prompt.contains("Fixture prompt"))
    );
}

/// A worktree summon is the same managed worktree `agent create` makes:
/// the employee task runs in the detached checkout and its assignment
/// names that path, not the supervisor's primary checkout. The launch
/// fails on a missing provider binary — after the task and worktree
/// persist — so the assertions read the persisted session.
#[test]
fn boss_summon_runs_the_employee_in_a_managed_worktree() {
    use waku_protocol::boss::BossOperation;
    let root = std::env::temp_dir().join(format!("boss-worktree-{}", Uuid::new_v4()));
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let git = |args: &[&str]| {
        let output = crate::command_env::search_path_command("git")
            .args(args)
            .current_dir(&project)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "--quiet", "-b", "main"]);
    git(&["config", "core.autocrlf", "false"]);
    std::fs::write(project.join("README.md"), "main\n").unwrap();
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Goddard Tests",
        "-c",
        "user.email=waku@example.com",
        "commit",
        "--quiet",
        "-m",
        "initial",
    ]);

    let (backend, boss) = surface_test_backend(&root);
    backend.boss.set_session_id(boss).unwrap();
    let mut daemon_settings = backend.settings.get();
    daemon_settings.provider_binary_overrides.insert(
        ProviderKind::Codex,
        root.join("missing-codex").display().to_string(),
    );
    backend.settings.replace(daemon_settings).unwrap();

    let persona = backend.boss.document().personas[0].id;
    let result = backend.handle_boss_operation(
        Some(boss),
        BossOperation::Summon {
            purpose: None,
            assignment_kind: Some(waku_protocol::boss::PlanAssignmentKind::Implementation),
            persona_id: Some(persona),

            job_title: "Worktree job".into(),
            prompt: "Summarize the diff".into(),
            project: project.display().to_string(),
            provider: Some(ProviderKind::Codex),
            model: None,
            reasoning_effort: None,
            service_tier: None,
            workspace: Some(AgentWorkspace::Worktree),
            base_branch: Some("main".into()),
            adopt_worktree: None,
            permissions: None,
            boss_authority: false,
            work_goal: waku_protocol::boss::EmployeeGoal::Errand,
            icon: None,
            resources: None,
            allow_burst: false,
            group_id: None,
            priority: None,
            outcome_id: None,
            new_outcome: None,
            prerequisites: Vec::new(),
            after_success: None,
            finishes_outcome: false,
            plan: None,
            item: None,
            request_id: None,
            needs_attention: false,
        },
        &EventSink::detached(),
    );
    assert!(result.is_err());
    let mut state = backend.task_state.lock();
    let session = state
        .sessions
        .iter_mut()
        .find(|session| session.id != boss)
        .expect("the employee task persisted before the failed launch");
    backend.task_store.hydrate(session).unwrap();
    let SessionWorkspace::Worktree {
        path, base_branch, ..
    } = &session.workspace
    else {
        panic!("expected a worktree workspace")
    };
    assert_eq!(base_branch.as_deref(), Some("main"));
    let repository = dunce::canonicalize(&project).unwrap();
    let worktrees = repository.parent().unwrap().join("worktrees");
    assert!(path.starts_with(&worktrees));
    assert!(path.is_dir());
    assert!(crate::worktree::is_linked_worktree(path));
    assert_eq!(session.messages[0].content, "Summarize the diff");
    assert!(backend.boss.is_employee(session.id));
    assert!(session.boss_managed);
    drop(state);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// The summon marker freezes the card's identity — name, avatar seed,
/// job title, and the resolved icon — so the transcript still resolves
/// it after the roster record retires or the task archives. The missing
/// provider binary fails the launch after the marker persists, so the
/// assertions read the supervisor's stored transcript.
#[test]
fn boss_summon_marker_freezes_the_card_identity() {
    use waku_protocol::boss::BossOperation;
    let root = std::env::temp_dir().join(format!("boss-summon-card-{}", Uuid::new_v4()));
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let (backend, boss) = surface_test_backend(&root);
    backend.boss.set_session_id(boss).unwrap();
    let mut daemon_settings = backend.settings.get();
    daemon_settings.provider_binary_overrides.insert(
        ProviderKind::Codex,
        root.join("missing-codex").display().to_string(),
    );
    backend.settings.replace(daemon_settings).unwrap();

    let persona = backend.boss.document().personas[0].id;
    let result = backend.handle_boss_operation(
        Some(boss),
        BossOperation::Summon {
            purpose: None,
            assignment_kind: Some(waku_protocol::boss::PlanAssignmentKind::Implementation),
            persona_id: Some(persona),

            job_title: "Release checks".into(),
            prompt: "Summarize the diff".into(),
            project: project.display().to_string(),
            provider: Some(ProviderKind::Codex),
            model: None,
            reasoning_effort: None,
            service_tier: None,
            workspace: None,
            base_branch: None,
            adopt_worktree: None,
            permissions: None,
            boss_authority: false,
            work_goal: waku_protocol::boss::EmployeeGoal::Errand,
            icon: Some(waku_protocol::custom_commands::CustomCommandIcon::Beaker),
            resources: None,
            allow_burst: false,
            group_id: None,
            priority: None,
            outcome_id: None,
            new_outcome: None,
            prerequisites: Vec::new(),
            after_success: None,
            finishes_outcome: false,
            plan: None,
            item: None,
            request_id: None,
            needs_attention: false,
        },
        &EventSink::detached(),
    );
    assert!(result.is_err());
    let employee = backend
        .boss
        .document()
        .employees
        .iter()
        .find(|entry| entry.supervisor_id == boss)
        .expect("the summon persisted a roster record")
        .clone();
    let marker = {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == boss)
            .expect("the supervisor session persisted");
        backend.task_store.hydrate(session).unwrap();
        session
            .transcript_blocks
            .iter()
            .flat_map(|block| block.activities.iter())
            .find(|activity| {
                activity.tool_name.as_deref() == Some(waku_protocol::model::BOSS_SUMMON_TOOL_NAME)
            })
            .cloned()
            .expect("the summon marker landed in the transcript")
    };
    let card = waku_protocol::model::BossSummonCard::parse(
        marker
            .arguments
            .as_deref()
            .expect("the marker carries arguments"),
    )
    .expect("the marker arguments parse as a summon card");
    assert_eq!(card.session_id, employee.session_id);
    assert_eq!(card.name, employee.identity.name);
    assert_eq!(card.avatar_seed, employee.identity.avatar_seed);
    assert_eq!(card.job_title, employee.job_title);
    assert_eq!(
        card.icon,
        Some(waku_protocol::custom_commands::CustomCommandIcon::Beaker)
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// The live summon card must reach the supervisor's stream: `boss summon`
/// requests carry a nil runtime id, and the hub drops events addressed to
/// anything but the session's registered runtime. Capacity stays full so
/// the ticket queues without launching a provider, and the tapped hub
/// plays the attached client.
#[test]
fn boss_summon_card_event_reaches_the_registered_runtime() {
    use waku_protocol::boss::{BossResult, EmployeeLifecycle};
    let root = std::env::temp_dir().join(format!("boss-summon-live-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    let _held = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");
    let runtime_id = backend.sessions.lock().get(&boss).unwrap().runtime_id;

    // The request sink the agent CLI shapes — the supervisor's session id
    // with a nil runtime — over a hub that knows the real one.
    let sink = EventSink::detached().begin_session_runtime(boss, runtime_id);
    let tapped = sink.tapped_events();
    let sink = sink.for_session(boss, Uuid::nil());

    let result = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "Live card",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &sink,
        )
        .expect("at capacity the summon must still be accepted");
    let BossResult::Summoned {
        session_id: employee_id,
        state,
        ..
    } = result
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);

    let events: Vec<_> = tapped
        .try_iter()
        .filter_map(|message| match message {
            crate::ServerMessage::Event(event) => Some(event),
            _ => None,
        })
        .collect();
    assert_eq!(events.len(), 1, "the summon emits exactly one live event");
    let event = &events[0];
    assert_eq!(event.session_id, boss);
    assert_eq!(event.runtime_id, runtime_id);
    assert_eq!(event.event.kind, "richActivity");
    let item: crate::model::ActivityItem =
        serde_json::from_value(event.event.payload.clone()).unwrap();
    assert_eq!(
        item.tool_name.as_deref(),
        Some(waku_protocol::model::BOSS_SUMMON_TOOL_NAME)
    );
    let live_card = waku_protocol::model::BossSummonCard::parse(
        item.arguments
            .as_deref()
            .expect("the event carries the card"),
    )
    .expect("the event arguments parse as a summon card");
    assert_eq!(live_card.session_id, employee_id);

    // The live card is the same one the transcript persisted — the marker
    // remains the card's durable copy independent of runtime availability.
    let persisted = {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == boss)
            .expect("the supervisor session persisted");
        backend.task_store.hydrate(session).unwrap();
        session
            .transcript_blocks
            .iter()
            .flat_map(|block| block.activities.iter())
            .find(|activity| {
                activity.tool_name.as_deref() == Some(waku_protocol::model::BOSS_SUMMON_TOOL_NAME)
            })
            .and_then(|activity| activity.arguments.clone())
            .expect("the summon marker landed in the transcript")
    };
    assert_eq!(item.arguments.as_deref(), Some(persisted.as_str()));

    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// Test scaffolding for the worktree-adoption tests: a Git project,
/// a backend whose provider binary is missing so every launch fails
/// after the session persists, and a summon builder.
struct AdoptFixture {
    root: PathBuf,
    project: PathBuf,
    backend: WakuBackend,
    boss: Uuid,
}

impl AdoptFixture {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!("boss-adopt-{label}-{}", Uuid::new_v4()));
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let git = |args: &[&str]| {
            let output = crate::command_env::search_path_command("git")
                .args(args)
                .current_dir(&project)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "--quiet", "-b", "main"]);
        git(&["config", "core.autocrlf", "false"]);
        std::fs::write(project.join("README.md"), "main\n").unwrap();
        git(&["add", "."]);
        git(&[
            "-c",
            "user.name=Goddard Tests",
            "-c",
            "user.email=waku@example.com",
            "commit",
            "--quiet",
            "-m",
            "initial",
        ]);

        let (backend, boss) = surface_test_backend(&root);
        backend.boss.set_session_id(boss).unwrap();
        let mut daemon_settings = backend.settings.get();
        daemon_settings.provider_binary_overrides.insert(
            ProviderKind::Codex,
            root.join("missing-codex").display().to_string(),
        );
        backend.settings.replace(daemon_settings).unwrap();
        Self {
            root,
            project,
            backend,
            boss,
        }
    }

    fn summon(
        &self,
        workspace: Option<AgentWorkspace>,
        adopt_worktree: Option<PathBuf>,
    ) -> anyhow::Result<waku_protocol::boss::BossResult> {
        use waku_protocol::boss::BossOperation;
        self.backend.handle_boss_operation(
            Some(self.boss),
            BossOperation::Summon {
                purpose: Some(waku_protocol::boss::EmployeePurpose::Building),
                assignment_kind: Default::default(),
                persona_id: Some(self.backend.boss.document().personas[0].id),
                job_title: "Adopt job".into(),
                prompt: "Continue the work".into(),
                project: self.project.display().to_string(),
                provider: Some(ProviderKind::Codex),
                model: None,
                reasoning_effort: None,
                service_tier: None,
                workspace,
                base_branch: Some("main".into()),
                adopt_worktree,
                permissions: None,
                boss_authority: false,
                work_goal: waku_protocol::boss::EmployeeGoal::Errand,
                icon: None,
                resources: None,
                allow_burst: false,
                group_id: None,
                priority: None,
                outcome_id: None,
                new_outcome: None,
                prerequisites: Vec::new(),
                after_success: None,
                finishes_outcome: false,
                plan: None,
                item: None,
                request_id: None,
                needs_attention: false,
            },
            &EventSink::detached(),
        )
    }

    /// The newest non-boss session's workspace — summons land one
    /// each, so index order tracks summon order.
    fn session_workspace(&self, index: usize) -> (Uuid, SessionWorkspace) {
        let state = self.backend.task_state.lock();
        let session = state
            .sessions
            .iter()
            .filter(|session| session.id != self.boss)
            .nth(index)
            .expect("the employee session persisted");
        (session.id, session.workspace.clone())
    }

    fn workspace_path(&self, index: usize) -> PathBuf {
        let (_, workspace) = self.session_workspace(index);
        match workspace {
            SessionWorkspace::Worktree { path, .. } => path,
            other => panic!("expected a worktree workspace, got {other:?}"),
        }
    }
}

impl Drop for AdoptFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// `workspace: "adopt"` hands a finished employee's daemon worktree to
/// a new summon: the adopter's session binds the same checkout with
/// its dirty state untouched, the previous session stops claiming it,
/// and the assignment names the previous owner.
#[test]
fn boss_summon_adopts_a_finished_employees_worktree() {
    use waku_protocol::boss::{BossOperation, EmployeeControl};
    let fixture = AdoptFixture::new("adopt");

    // The first employee launches into a managed worktree, fails to
    // start its provider, and expires — the worktree stays on disk.
    assert!(
        fixture
            .summon(Some(AgentWorkspace::Worktree), None)
            .is_err()
    );
    let (dead_id, _) = fixture.session_workspace(0);
    let worktree_path = fixture.workspace_path(0);
    std::fs::write(worktree_path.join("wip.txt"), "uncommitted work\n").unwrap();

    // The adopter's own launch fails the same way, but the session it
    // leaves behind owns the adopted checkout.
    assert!(
        fixture
            .summon(Some(AgentWorkspace::Adopt), Some(worktree_path.clone()))
            .is_err()
    );
    let (adopter_id, workspace) = fixture.session_workspace(1);
    let SessionWorkspace::Worktree {
        path,
        base_branch,
        adopted_by,
        ..
    } = &workspace
    else {
        panic!("expected a worktree workspace")
    };
    assert_eq!(*path, worktree_path);
    assert_eq!(base_branch.as_deref(), Some("main"));
    assert!(adopted_by.is_none());
    assert_eq!(
        std::fs::read_to_string(worktree_path.join("wip.txt")).unwrap(),
        "uncommitted work\n"
    );

    // Ownership moved: the dead employee's session records the
    // adopter and no longer claims the path.
    let SessionWorkspace::Worktree {
        adopted_by: dead_adopted_by,
        ..
    } = fixture.session_workspace(0).1
    else {
        panic!("expected a worktree workspace")
    };
    assert_eq!(dead_adopted_by, Some(adopter_id));

    // The assignment tells the adopter whose work it inherited.
    {
        let mut state = fixture.backend.task_state.lock();
        let adopter = state
            .sessions
            .iter_mut()
            .find(|session| session.id == adopter_id)
            .unwrap();
        fixture.backend.task_store.hydrate(adopter).unwrap();
        let dead_name = fixture
            .backend
            .boss
            .employee(dead_id)
            .unwrap()
            .identity
            .name;
        assert!(
            adopter.messages.iter().any(|message| message
                .content
                .contains(&format!("adopted from {dead_name}"))),
            "the envelope should name the previous owner"
        );
    }

    // The dead employee cannot resume into the adopted checkout.
    let resume = fixture.backend.handle_boss_operation(
        Some(fixture.boss),
        BossOperation::Control {
            session_id: dead_id,
            action: EmployeeControl::Prompt {
                prompt: "keep going".into(),
                delivery: Some(AgentPromptDelivery::Interrupt),
            },
        },
        &EventSink::detached(),
    );
    let error = format!("{:#}", resume.unwrap_err());
    assert!(error.contains("worktree was adopted"), "{error}");
}

/// The same refusal reaches every prompt entry point — `agent prompt`
/// is the one the app and `goddard-agent prompt` share: an adopted
/// employee cannot resurrect, the error names why, and the record
/// stays expired.
#[test]
fn an_agent_prompt_to_an_adopted_employee_refuses() {
    let fixture = AdoptFixture::new("refuse-prompt");
    let mut settings = fixture.backend.settings.get();
    settings.agent_tools_enabled = true;
    fixture.backend.settings.replace(settings).unwrap();

    assert!(
        fixture
            .summon(Some(AgentWorkspace::Worktree), None)
            .is_err()
    );
    let (dead_id, _) = fixture.session_workspace(0);
    let worktree_path = fixture.workspace_path(0);
    assert!(
        fixture
            .summon(Some(AgentWorkspace::Adopt), Some(worktree_path))
            .is_err()
    );
    assert!(fixture.backend.boss.employee(dead_id).unwrap().expired());

    let error = fixture
        .backend
        .agent_prompt(
            None,
            Some(dead_id),
            None,
            None,
            "keep going".into(),
            AgentPromptDelivery::Interrupt,
            EventSink::detached(),
        )
        .unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("worktree was adopted"), "{text}");
    assert!(fixture.backend.boss.employee(dead_id).unwrap().expired());
}

/// Adoption refuses worktrees it cannot safely take: a live owner's,
/// a checkout that is not a daemon worktree of the project repo, a
/// path nobody owns, and a summon missing its field pair.
#[test]
fn boss_summon_rejects_unadoptable_worktrees() {
    let fixture = AdoptFixture::new("reject");
    let adopt = |path: PathBuf| fixture.summon(Some(AgentWorkspace::Adopt), Some(path));

    // A live owner's worktree rejects, naming the holder.
    let live = fixture
        .backend
        .boss
        .prepare_employee(
            fixture.boss,
            Some(fixture.backend.boss.document().personas[0].id),
            "Live job".into(),
            None,
            false,
            waku_protocol::boss::EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    let live_id = live.session_id;
    let live_name = live.identity.name.clone();
    fixture.backend.boss.add_employee(live).unwrap();
    let live_worktree = crate::worktree::create(
        &dunce::canonicalize(&fixture.project).unwrap(),
        None,
        Some("main"),
        false,
        &[],
    )
    .unwrap();
    let mut live_session = AgentSession::new(
        fixture
            .backend
            .register_agent_project(&dunce::canonicalize(&fixture.project).unwrap())
            .unwrap()
            .0,
        ProviderKind::Codex,
    );
    live_session.id = live_id;
    live_session.boss_managed = true;
    live_session.workspace = SessionWorkspace::Worktree {
        path: live_worktree.path.clone(),
        name: live_worktree.name,
        branch: None,
        base_branch: Some("main".into()),
        adopted_by: None,
        borrowed: false,
    };
    {
        let mut state = fixture.backend.task_state.lock();
        state.push_session(live_session);
        fixture.backend.task_store.save(&mut state).unwrap();
    }
    let error = format!("{:#}", adopt(live_worktree.path.clone()).unwrap_err());
    assert!(error.contains("still owned"), "{error}");
    assert!(error.contains(&live_name), "{error}");

    // A plain checkout — the project itself — is not a worktree.
    let error = format!("{:#}", adopt(fixture.project.clone()).unwrap_err());
    assert!(error.contains("not a registered worktree"), "{error}");

    // A worktree of a different repository is still not the project's.
    let foreign = fixture.root.join("foreign");
    std::fs::create_dir_all(&foreign).unwrap();
    let git = |args: &[&str]| {
        let output = crate::command_env::search_path_command("git")
            .args(args)
            .current_dir(&foreign)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}");
    };
    git(&["init", "--quiet", "-b", "main"]);
    std::fs::write(foreign.join("f.txt"), "f\n").unwrap();
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Goddard Tests",
        "-c",
        "user.email=waku@example.com",
        "commit",
        "--quiet",
        "-m",
        "initial",
    ]);
    let foreign_worktree =
        crate::worktree::create(&foreign, None, Some("main"), false, &[]).unwrap();
    let error = format!("{:#}", adopt(foreign_worktree.path).unwrap_err());
    assert!(error.contains("not a registered worktree"), "{error}");

    // A path Git never registered reports as not daemon-managed.
    let error = format!("{:#}", adopt(fixture.root.join("missing")).unwrap_err());
    assert!(error.contains("does not exist"), "{error}");

    // The field pair is validated before anything else.
    let error = format!(
        "{:#}",
        fixture
            .summon(Some(AgentWorkspace::Adopt), None)
            .unwrap_err()
    );
    assert!(error.contains("require an adoptWorktree"), "{error}");
    let error = format!(
        "{:#}",
        fixture
            .summon(
                Some(AgentWorkspace::Worktree),
                Some(fixture.project.clone())
            )
            .unwrap_err()
    );
    assert!(error.contains("only applies"), "{error}");
}

/// A summon's `reasoningEffort` pins the employee's session effort like
/// `setModel` does: the resolved model's catalog bounds it, and an
/// unsupported id fails the summon before the task persists — it does
/// not silently launch the employee at another effort. The missing
/// provider binary fails the launch after a valid summon persists its
/// session, so the assertions read the persisted record.
#[test]
fn boss_summon_validates_the_requested_reasoning_effort() {
    use waku_protocol::boss::BossOperation;
    let root = std::env::temp_dir().join(format!("boss-effort-{}", Uuid::new_v4()));
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let (backend, boss) = surface_test_backend(&root);
    backend.boss.set_session_id(boss).unwrap();
    let mut daemon_settings = backend.settings.get();
    daemon_settings.provider_binary_overrides.insert(
        ProviderKind::Codex,
        root.join("missing-codex").display().to_string(),
    );
    backend.settings.replace(daemon_settings).unwrap();

    // Effort validation resolves against the live catalog — a probed cache
    // or the shipped fallback — so pick a listed reasoning model and one of
    // its valid efforts instead of assuming gpt-5.5.
    let catalog = crate::model_catalog::cached_models(ProviderKind::Codex)
        .unwrap_or_else(|| crate::model_catalog::fallback_models(ProviderKind::Codex));
    let catalog_model = catalog
        .iter()
        .find(|model| !model.reasoning_efforts.is_empty())
        .expect("the codex catalog lists at least one reasoning model");
    let model_id = catalog_model.id.clone();
    let valid_effort = catalog_model
        .reasoning_efforts
        .iter()
        .map(|option| option.id.clone())
        .find(|id| id == "high")
        .unwrap_or_else(|| catalog_model.reasoning_efforts[0].id.clone());

    let persona = backend.boss.document().personas[0].id;
    let summon = |effort: Option<&str>| {
        backend.handle_boss_operation(
            Some(boss),
            BossOperation::Summon {
                purpose: Some(waku_protocol::boss::EmployeePurpose::Building),
                assignment_kind: Default::default(),
                persona_id: Some(persona),

                job_title: "Verify".into(),
                prompt: "Check the build".into(),
                project: project.display().to_string(),
                provider: Some(ProviderKind::Codex),
                model: Some(model_id.clone()),
                reasoning_effort: effort.map(str::to_owned),
                service_tier: None,
                workspace: None,
                base_branch: None,
                adopt_worktree: None,
                permissions: None,
                boss_authority: false,
                work_goal: waku_protocol::boss::EmployeeGoal::Errand,
                icon: None,
                resources: None,
                allow_burst: false,
                group_id: None,
                priority: None,
                outcome_id: None,
                new_outcome: None,
                prerequisites: Vec::new(),
                after_success: None,
                finishes_outcome: false,
                plan: None,
                item: None,
                request_id: None,
                needs_attention: false,
            },
            &EventSink::detached(),
        )
    };

    let error = summon(Some("bogus")).unwrap_err().to_string();
    assert!(
        error.contains(&format!(
            "reasoning effort \"bogus\" is not supported by model \"{model_id}\""
        )),
        "unexpected error: {error}"
    );
    assert_eq!(
        backend.task_state.lock().sessions.len(),
        1,
        "a rejected summon persists no employee task"
    );

    assert!(summon(Some(valid_effort.as_str())).is_err());
    let session = backend
        .task_state
        .lock()
        .sessions
        .iter()
        .find(|session| session.id != boss)
        .expect("the employee task persisted before the failed launch")
        .clone();
    assert_eq!(
        session.reasoning_effort.as_deref(),
        Some(valid_effort.as_str())
    );

    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn managed_access_mode_survives_skeleton_saves_and_explicit_changes() {
    for mode in [
        crate::model::RuntimeMode::FullAccess,
        crate::model::RuntimeMode::Ask,
    ] {
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        session.boss_managed = true;
        session.runtime_mode = mode;
        let mut skeleton = session.list_projection();
        skeleton.updated_at += 1;
        merge_stale_session_metadata(&mut session, skeleton);
        assert_eq!(session.runtime_mode, mode);

        let mut edited = session.clone();
        edited.runtime_mode = crate::model::RuntimeMode::AutoAcceptEdits;
        edited.updated_at += 1;
        merge_stale_session_metadata(&mut session, edited);
        assert_eq!(
            session.runtime_mode,
            crate::model::RuntimeMode::AutoAcceptEdits
        );
    }
}

#[test]
fn summoned_employee_inherits_saved_supervisor_access_before_hydration() {
    for mode in [
        crate::model::RuntimeMode::FullAccess,
        crate::model::RuntimeMode::Ask,
    ] {
        let root = std::env::temp_dir().join(format!("summon-access-{}", Uuid::new_v4()));
        let (backend, boss) = summon_test_backend(&root);
        {
            let mut state = backend.task_state.lock();
            let session = state.session_mut(boss).unwrap();
            backend.task_store.hydrate(session).unwrap();
            session.runtime_mode = mode;
            backend.task_store.save(&mut state).unwrap();
            // A restart loads list columns; access posture is still in the blob.
            *state = backend.task_store.load().unwrap();
            assert!(
                !state
                    .sessions
                    .iter()
                    .find(|s| s.id == boss)
                    .unwrap()
                    .detail_loaded
            );
        }
        set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 1);
        let BossResult::Summoned { session_id, .. } = backend
            .handle_boss_operation(
                Some(boss),
                summon_op(
                    &backend,
                    &root,
                    "inherits access",
                    ProviderKind::Codex,
                    Some("gpt-5.5"),
                ),
                &EventSink::detached(),
            )
            .unwrap()
        else {
            panic!("expected queued employee");
        };
        assert_eq!(
            backend
                .task_state
                .lock()
                .sessions
                .iter()
                .find(|s| s.id == session_id)
                .unwrap()
                .runtime_mode,
            mode
        );
        drop(backend);
        let _ = std::fs::remove_dir_all(root);
    }
}

/// A backend wired for summon-queue tests: the boss session id set,
/// the broker ledger rooted inside the temp dir (never the host's),
/// and every provider binary pointed at a missing path so a granted
/// dispatch fails deterministically at launch.
fn summon_test_backend(root: &Path) -> (WakuBackend, Uuid) {
    let (backend, boss) = surface_test_backend(root);
    backend.boss.set_session_id(boss).unwrap();
    *backend.broker_root.lock() = Some(root.join("broker"));
    let mut daemon_settings = backend.settings.get();
    for provider in [ProviderKind::Claude, ProviderKind::Codex] {
        daemon_settings.provider_binary_overrides.insert(
            provider,
            root.join(format!("missing-{}", provider.id()))
                .display()
                .to_string(),
        );
    }
    backend.settings.replace(daemon_settings).unwrap();
    // Finish reports deliver to the supervisor through the normal
    // prompt path — a control driver stands in for its runtime.
    backend.sessions.lock().insert(
        boss,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(Arc::new(CaptureDriver::default())),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.to_path_buf(),
        },
    );
    (backend, boss)
}

/// Hold one model claim in the test broker as the daemon — the same
/// key admission counts against, so queued tickets see a full pool
/// without a real runtime. Returns `(task, reservation)` for release.
fn hold_model_slot(backend: &WakuBackend, provider: ProviderKind, model: &str) -> (Uuid, Uuid) {
    let task = Uuid::new_v4();
    let reservation = Uuid::new_v4();
    let attempt = backend
        .resource_broker()
        .unwrap()
        .try_admission(
            task,
            reservation,
            waku_protocol::resources::ResourceSet::default(),
            "capacity fixture".into(),
            waku_protocol::resources::AdmissionClaim {
                daemon: backend.boss.document().identity.id,
                provider: provider.id().into(),
                model: model.into(),
                // The fixture's own claim always grants — the limits
                // it pretends to hold gate only itself, while real
                // tickets count the reservation it leaves behind.
                live_limit: u32::MAX,
                hard_cap: u32::MAX,
                allow_burst: false,
                skip_wait_order: false,
            },
        )
        .unwrap();
    assert!(attempt.granted, "fixture slot could not be held");
    (task, reservation)
}

/// Upsert one provider/model rule into the durable policy — the
/// revision comes from the document so repeated calls stay linear.
fn set_model_policy(
    backend: &WakuBackend,
    provider: ProviderKind,
    model: &str,
    live_limit: u32,
    hard_cap: u32,
) {
    let mut policy = backend.boss.document().resource_policy.clone();
    policy
        .model_limits
        .retain(|rule| !(rule.provider == provider && rule.model == model));
    policy.model_limits.push(waku_protocol::boss::ModelLimit {
        provider,
        model: model.into(),
        live_limit,
        hard_cap,
    });
    backend
        .boss
        .set_resource_policy(None, policy.revision, policy.model_limits, policy.host)
        .unwrap();
}

/// Pick a provider model and an effort that differs from its effective
/// default, keeping setModel fixtures valid with either the shipped or
/// locally discovered catalog.
fn catalog_model_and_non_default_effort(provider: ProviderKind) -> (String, String) {
    let catalog = crate::model_catalog::cached_models(provider)
        .unwrap_or_else(|| crate::model_catalog::fallback_models(provider));
    catalog
        .iter()
        .find_map(|model| {
            let default_effort = model.default_reasoning_effort.as_deref().or_else(|| {
                model
                    .reasoning_efforts
                    .first()
                    .map(|option| option.id.as_str())
            });
            let effort = model
                .reasoning_efforts
                .iter()
                .find(|option| Some(option.id.as_str()) != default_effort)?;
            Some((model.id.clone(), effort.id.clone()))
        })
        .expect("the provider catalog must list a model with a non-default reasoning effort")
}

/// Windows keeps a directory undeletable while a handle inside it is still
/// draining — retry the teardown briefly rather than racing shutdown.
fn remove_tree(path: impl AsRef<Path>) {
    let path = path.as_ref();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        match std::fs::remove_dir_all(path) {
            Ok(()) => return,
            Err(e) if std::time::Instant::now() < deadline => {
                let _ = e;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            // Windows holds onto open files indefinitely — a live backend or
            // drained-later handle makes removal impossible, and a stale temp
            // directory is a harmless test artifact there.
            Err(e) if cfg!(windows) => {
                eprintln!("leaving {} behind: {e}", path.display());
                return;
            }
            Err(e) => panic!("remove_dir_all {}: {e}", path.display()),
        }
    }
}

/// A provider-binary override that exists on every host: the probe only
/// requires the path to be a file, and the controlled driver never spawns.
fn stub_binary(root: impl AsRef<Path>, name: &str) -> String {
    let path = root.as_ref().join(name);
    std::fs::write(
        &path, "stub
",
    )
    .unwrap();
    path.display().to_string()
}

fn summon_op(
    backend: &WakuBackend,
    root: &Path,
    job: &str,
    provider: ProviderKind,
    model: Option<&str>,
) -> waku_protocol::boss::BossOperation {
    waku_protocol::boss::BossOperation::Summon {
        purpose: None,
        assignment_kind: Some(waku_protocol::boss::PlanAssignmentKind::Implementation),
        persona_id: Some(backend.boss.document().personas[0].id),
        job_title: job.into(),
        prompt: format!("Work on {job}"),
        project: root.join("repo").display().to_string(),
        provider: Some(provider),
        model: model.map(str::to_owned),
        reasoning_effort: None,
        service_tier: None,
        workspace: None,
        base_branch: None,
        adopt_worktree: None,
        permissions: None,
        boss_authority: false,
        work_goal: waku_protocol::boss::EmployeeGoal::Errand,
        icon: None,
        resources: None,
        allow_burst: false,
        group_id: None,
        priority: None,
        outcome_id: None,
        new_outcome: None,
        prerequisites: Vec::new(),
        after_success: None,
        finishes_outcome: false,
        plan: None,
        item: None,
        request_id: None,
        needs_attention: false,
    }
}

#[test]
fn summon_attention_flag_is_persisted_on_employee() {
    use waku_protocol::boss::BossOperation;

    let root = std::env::temp_dir().join(format!("summon-attention-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    let mut operation = summon_op(
        &backend,
        &root,
        "attention",
        ProviderKind::Codex,
        Some("gpt-5.5"),
    );
    if let BossOperation::Summon {
        needs_attention, ..
    } = &mut operation
    {
        *needs_attention = true;
    }

    let result = backend.handle_boss_operation(Some(boss), operation, &EventSink::detached());
    assert!(
        result.is_err(),
        "the test backend deliberately has no Codex executable"
    );
    let document = backend.boss.document();
    let employee = document
        .employees
        .iter()
        .find(|employee| employee.supervisor_id == boss && employee.job_title == "attention")
        .expect("the summon persists an employee record before launch");
    assert!(employee.needs_attention);
    assert_eq!(employee.attention_viewed_at, None);
    assert!(
        employee.expired(),
        "the deliberately missing provider failed launch"
    );
}

/// The summon-time Boss grant crosses the daemon boundary only for the
/// boss or a human: the wire field lands on the record, while an
/// employee caller's identical request is refused before admission.
#[test]
fn summon_boss_authority_is_a_boss_only_grant() {
    use waku_protocol::boss::BossOperation;

    let root = std::env::temp_dir().join(format!("summon-authority-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    let mut operation = summon_op(
        &backend,
        &root,
        "deputy",
        ProviderKind::Codex,
        Some("gpt-5.5"),
    );
    if let BossOperation::Summon { boss_authority, .. } = &mut operation {
        *boss_authority = true;
    }
    // The deliberately missing provider fails the launch, but the grant
    // is already on the durable record — a restart keeps it visible.
    let _ = backend.handle_boss_operation(Some(boss), operation, &EventSink::detached());
    let document = backend.boss.document();
    let deputy = document
        .employees
        .iter()
        .find(|employee| employee.job_title == "deputy")
        .expect("the summon persists an employee record before launch");
    assert!(deputy.boss_authority);
    let deputy_id = deputy.session_id;
    drop(document);

    // An employee's own summon cannot mint the grant — not even the
    // granted employee for a child. Admission rejects before a record.
    for (caller, title) in [(deputy_id, "heir"), (Uuid::new_v4(), "imposter")] {
        let mut claim = summon_op(&backend, &root, title, ProviderKind::Codex, Some("gpt-5.5"));
        if let BossOperation::Summon { boss_authority, .. } = &mut claim {
            *boss_authority = true;
        }
        let result = backend.handle_boss_operation(Some(caller), claim, &EventSink::detached());
        let error = result.expect_err("the grant request must be refused");
        assert!(
            error.to_string().contains("only the boss or a human"),
            "unexpected rejection: {error:#}"
        );
        assert!(
            !backend
                .boss
                .document()
                .employees
                .iter()
                .any(|employee| employee.job_title == title),
            "a refused summon left an employee record"
        );
    }
}

/// Exercise the asynchronous scheduler used in production, including dispatch
/// while the summon RPC is preparing its response. The provider prompt is
/// gated so a dispatch intent alone cannot accidentally satisfy confirmation.
#[test]
fn summon_response_waits_for_completed_dispatch() {
    use waku_protocol::boss::{BossOperation, BossResult, EmployeeLifecycle};
    let root = std::env::temp_dir().join(format!("summon-confirm-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    backend
        .summon_scheduler_started
        .store(true, std::sync::atomic::Ordering::Release);
    let mut operation = summon_op(
        &backend,
        &root,
        "start",
        ProviderKind::Codex,
        Some("gpt-5.5"),
    );
    if let BossOperation::Summon { workspace, .. } = &mut operation {
        *workspace = Some(AgentWorkspace::Local);
    }
    let capture = Arc::new(CaptureDriver::default());
    let prompt_guard = capture.prompts.lock();
    std::thread::scope(|scope| {
        let (sent, received) = std::sync::mpsc::channel();
        let backend = &backend;
        scope.spawn(move || {
            sent.send(backend.handle_boss_operation(Some(boss), operation, &EventSink::detached()))
                .unwrap();
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        let employee = loop {
            if let Some(employee) = backend.boss.queued_heads().first().cloned() {
                break employee;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "summon did not enqueue"
            );
            std::thread::yield_now();
        };
        backend.sessions.lock().insert(
            employee.session_id,
            RuntimeEntry {
                mode: Default::default(),
                _admission: None,
                plan_gate: None,
                runtime_id: Uuid::new_v4(),
                driver: DriverHandle::from_control(capture.clone()),
                stable: None,
                last_active: std::time::Instant::now(),
                resumable: false,
                computer_use_available: false,
                provider: ProviderKind::Codex,
                cwd: root.clone(),
            },
        );
        scope.spawn(move || {
            // The RPC must release this lock before waiting for admission.
            {
                let _guard = backend.boss.operation_guard();
            }
            backend.run_summon_scheduler();
        });
        while backend.boss.employee_lifecycle(employee.session_id)
            != Some(EmployeeLifecycle::Dispatching)
        {
            assert!(
                std::time::Instant::now() < deadline,
                "dispatch was blocked by the summon RPC"
            );
            std::thread::yield_now();
        }
        assert!(
            matches!(
                received.recv_timeout(std::time::Duration::from_millis(100)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ),
            "dispatching is not a completed launch"
        );
        drop(prompt_guard);
        let result = received
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap()
            .unwrap();
        let BossResult::Summoned {
            state, admission, ..
        } = result
        else {
            panic!("expected summon")
        };
        assert_eq!(state, EmployeeLifecycle::Working);
        let admission = admission.unwrap();
        assert_eq!(admission.queue_position, None);
        assert!(admission.blocked_by.is_empty());
        assert_eq!(capture.prompts.lock().len(), 1);
    });
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn summon_response_waits_for_verified_queue_denial() {
    use waku_protocol::boss::{AdmissionBlocker, BossResult, EmployeeLifecycle};
    let root = std::env::temp_dir().join(format!("summon-denied-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 0);
    backend
        .summon_scheduler_started
        .store(true, std::sync::atomic::Ordering::Release);
    let operation = summon_op(
        &backend,
        &root,
        "wait",
        ProviderKind::Codex,
        Some("gpt-5.5"),
    );
    std::thread::scope(|scope| {
        let (sent, received) = std::sync::mpsc::channel();
        let backend = &backend;
        scope.spawn(move || {
            sent.send(backend.handle_boss_operation(Some(boss), operation, &EventSink::detached()))
                .unwrap();
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while backend.boss.queued_heads().is_empty() {
            assert!(
                std::time::Instant::now() < deadline,
                "summon did not enqueue"
            );
            std::thread::yield_now();
        }
        assert!(
            received.try_recv().is_err(),
            "an unattempted ticket is not verified queued"
        );
        backend.run_summon_scheduler();
        let BossResult::Summoned {
            state,
            admission,
            session_id,
        } = received
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap()
            .unwrap()
        else {
            panic!("expected summon")
        };
        assert_eq!(state, EmployeeLifecycle::Queued);
        let admission = admission.unwrap();
        assert_eq!(admission.queue_position, Some(1));
        assert!(
            admission
                .blocked_by
                .iter()
                .any(|blocker| matches!(blocker, AdmissionBlocker::ModelLimit { limit: 0, .. }))
        );
        assert!(!backend.sessions.lock().contains_key(&session_id));
    });
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn summon_response_times_out_without_inventing_admission() {
    let root = std::env::temp_dir().join(format!("summon-timeout-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 0);
    backend
        .summon_scheduler_started
        .store(true, std::sync::atomic::Ordering::Release);
    let mut operation = summon_op(
        &backend,
        &root,
        "wait",
        ProviderKind::Codex,
        Some("gpt-5.5"),
    );
    if let waku_protocol::boss::BossOperation::Summon { request_id, .. } = &mut operation {
        *request_id = Some(Uuid::new_v4());
    }
    let error = backend
        .handle_boss_operation(Some(boss), operation.clone(), &EventSink::detached())
        .unwrap_err();
    let employee = backend.boss.queued_heads().pop().unwrap();
    let message = error.to_string();
    assert!(
        message.contains("admission is not yet confirmed"),
        "{message}"
    );
    assert!(
        message.contains(&employee.session_id.to_string()),
        "{message}"
    );
    assert!(employee.ticket.unwrap().blocked_by.is_empty());
    backend.run_summon_scheduler();
    let retry = backend
        .handle_boss_operation(Some(boss), operation, &EventSink::detached())
        .unwrap();
    let waku_protocol::boss::BossResult::Summoned {
        session_id, state, ..
    } = retry
    else {
        panic!("expected summon")
    };
    assert_eq!(session_id, employee.session_id);
    assert_eq!(state, waku_protocol::boss::EmployeeLifecycle::Queued);
    assert_eq!(backend.boss.queued_heads().len(), 1);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn employee_purpose_admission_defaults_and_control_preserve_lifecycle() {
    use waku_protocol::boss::{
        BossOperation, BossResult, EmployeeControl, EmployeePurpose, PlanAssignmentKind,
    };
    let root = std::env::temp_dir().join(format!("employee-purpose-{}", Uuid::new_v4()));
    let (mut backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 0);
    let events = EventSink::detached();
    for (kind, explicit, expected) in [
        (
            Some(PlanAssignmentKind::Implementation),
            None,
            EmployeePurpose::Building,
        ),
        (
            Some(PlanAssignmentKind::Research),
            None,
            EmployeePurpose::Helping,
        ),
        (
            Some(PlanAssignmentKind::Implementation),
            Some(EmployeePurpose::Helping),
            EmployeePurpose::Helping,
        ),
        (
            None,
            Some(EmployeePurpose::Building),
            EmployeePurpose::Building,
        ),
    ] {
        let mut operation = summon_op(
            &backend,
            &root,
            "same title",
            ProviderKind::Codex,
            Some("gpt-5.5"),
        );
        if let BossOperation::Summon {
            assignment_kind,
            purpose,
            request_id,
            ..
        } = &mut operation
        {
            *assignment_kind = kind;
            *purpose = explicit;
            *request_id = Some(Uuid::new_v4());
        }
        let BossResult::Summoned { session_id, .. } = backend
            .handle_boss_operation(Some(boss), operation.clone(), &events)
            .unwrap()
        else {
            panic!("expected queued summon");
        };
        let before = backend.boss.employee(session_id).unwrap();
        assert_eq!(before.purpose, Some(expected));
        assert_eq!(before.assignment_kind, kind.unwrap_or_default());
        let BossResult::Summoned {
            session_id: retry, ..
        } = backend
            .handle_boss_operation(Some(boss), operation.clone(), &events)
            .unwrap()
        else {
            panic!("expected retry");
        };
        assert_eq!(retry, session_id);
        if let BossOperation::Summon { purpose, .. } = &mut operation {
            *purpose = Some(if expected == EmployeePurpose::Helping {
                EmployeePurpose::Building
            } else {
                EmployeePurpose::Helping
            });
        }
        assert!(
            backend
                .handle_boss_operation(Some(boss), operation, &events)
                .unwrap_err()
                .to_string()
                .contains("different summon")
        );
        let control = BossOperation::Control {
            session_id,
            action: EmployeeControl::SetPurpose {
                purpose: EmployeePurpose::Helping,
            },
        };
        assert!(
            backend
                .handle_boss_operation(Some(Uuid::new_v4()), control.clone(), &events)
                .is_err()
        );
        backend
            .handle_boss_operation(Some(boss), control, &events)
            .unwrap();
        let after = backend.boss.employee(session_id).unwrap();
        let mut expected_record = serde_json::to_value(&before).unwrap();
        expected_record["purpose"] = serde_json::json!("helping");
        assert_eq!(serde_json::to_value(after).unwrap(), expected_record);
        assert!(!backend.sessions.lock().contains_key(&session_id));
    }
    let persona_id = backend.boss.document().specialist_persona_ids
        [&waku_protocol::boss::PersonaDefaultRole::Researcher];
    for (kind, explicit, expected) in [
        (None, None, EmployeePurpose::Helping),
        (
            Some(PlanAssignmentKind::Implementation),
            None,
            EmployeePurpose::Building,
        ),
        (
            None,
            Some(EmployeePurpose::Helping),
            EmployeePurpose::Helping,
        ),
    ] {
        let mut operation = summon_op(
            &backend,
            &root,
            "persona default",
            ProviderKind::Codex,
            Some("gpt-5.5"),
        );
        if let BossOperation::Summon {
            persona_id: persona,
            assignment_kind,
            purpose,
            request_id,
            ..
        } = &mut operation
        {
            *persona = Some(persona_id);
            *assignment_kind = kind;
            *purpose = explicit;
            *request_id = Some(Uuid::new_v4());
        }
        let BossResult::Summoned { session_id, .. } = backend
            .handle_boss_operation(Some(boss), operation.clone(), &events)
            .unwrap()
        else {
            panic!("expected summon")
        };
        let employee = backend.boss.employee(session_id).unwrap();
        assert_eq!(employee.purpose, Some(expected));
        let mut persona = backend
            .boss
            .document()
            .personas
            .into_iter()
            .find(|entry| entry.id == persona_id)
            .unwrap();
        persona.default_purpose = Some(EmployeePurpose::Building);
        backend
            .boss
            .handle(
                Some(boss),
                BossOperation::UpsertPersona {
                    persona: persona.into(),
                },
            )
            .unwrap();
        assert_eq!(
            serde_json::to_value(backend.boss.employee(session_id).unwrap()).unwrap(),
            serde_json::to_value(employee).unwrap()
        );
        let BossResult::Summoned {
            session_id: retry, ..
        } = backend
            .handle_boss_operation(Some(boss), operation, &events)
            .unwrap()
        else {
            panic!("expected retry")
        };
        assert_eq!(retry, session_id);
    }
    let mut old_request = summon_op(
        &backend,
        &root,
        "legacy retry",
        ProviderKind::Codex,
        Some("gpt-5.5"),
    );
    if let BossOperation::Summon { request_id, .. } = &mut old_request {
        *request_id = Some(Uuid::new_v4());
    }
    let BossResult::Summoned {
        session_id: legacy_id,
        ..
    } = backend
        .handle_boss_operation(Some(boss), old_request.clone(), &events)
        .unwrap()
    else {
        panic!("expected summon");
    };
    let path = root.join("boss/boss.json");
    let mut document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let employee = document["employees"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|entry| entry["sessionId"] == serde_json::json!(legacy_id))
        .unwrap();
    employee.as_object_mut().unwrap().remove("purpose");
    let mut fingerprint: serde_json::Value =
        serde_json::from_str(employee["requestFingerprint"].as_str().unwrap()).unwrap();
    fingerprint.as_object_mut().unwrap().remove("purpose");
    employee["requestFingerprint"] =
        serde_json::json!(serde_json::to_string(&fingerprint).unwrap());
    std::fs::write(&path, serde_json::to_vec_pretty(&document).unwrap()).unwrap();
    backend.boss = Arc::new(crate::boss::BossService::open(root.join("boss")).unwrap());
    let BossResult::Summoned {
        session_id: replay, ..
    } = backend
        .handle_boss_operation(Some(boss), old_request.clone(), &events)
        .unwrap()
    else {
        panic!("expected legacy retry");
    };
    assert_eq!(replay, legacy_id);
    assert_eq!(backend.boss.employee(replay).unwrap().purpose, None);
    backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id: legacy_id,
                action: EmployeeControl::SetPurpose {
                    purpose: EmployeePurpose::Helping,
                },
            },
            &events,
        )
        .unwrap();
    let BossResult::Summoned {
        session_id: replay, ..
    } = backend
        .handle_boss_operation(Some(boss), old_request, &events)
        .unwrap()
    else {
        panic!("expected classified legacy retry");
    };
    assert_eq!(replay, legacy_id);
    assert_eq!(
        backend.boss.employee(replay).unwrap().purpose,
        Some(EmployeePurpose::Helping)
    );
    let mut missing = summon_op(
        &backend,
        &root,
        "unknown",
        ProviderKind::Codex,
        Some("gpt-5.5"),
    );
    if let BossOperation::Summon {
        assignment_kind, ..
    } = &mut missing
    {
        *assignment_kind = None;
    }
    assert!(
        backend
            .handle_boss_operation(Some(boss), missing, &events)
            .unwrap_err()
            .to_string()
            .contains("summon requires purpose")
    );
    assert_eq!(backend.boss.document().employees.len(), 8);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// At capacity a valid summon is not an error — it is a durable
/// queued ticket that creates no worktree, no runtime, and no claims.
/// The returned admission carries the position and the wait reason.
// Host resource supervision is Unix-only; the admission path bails elsewhere.
#[cfg(unix)]
#[test]
fn a_summon_at_capacity_admits_a_durable_queued_ticket() {
    use waku_protocol::boss::{AdmissionBlocker, BossResult, EmployeeLifecycle};
    let root = std::env::temp_dir().join(format!("summon-queued-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    let (held_task, held) = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");

    let result = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "queued job",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .expect("at capacity the summon must still be accepted");
    let BossResult::Summoned {
        session_id,
        state,
        admission,
    } = result
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);
    let admission = admission.expect("queued results carry an admission");
    assert_eq!(admission.queue_position, Some(1));
    assert!(
        admission
            .blocked_by
            .iter()
            .any(|blocker| matches!(blocker, AdmissionBlocker::ModelLimit { used: 1, limit: 1 })),
        "expected the full pool as the wait reason: {:?}",
        admission.blocked_by
    );

    // Nothing but the shell exists: no runtime, no started turn, and
    // the ledger still holds only the fixture slot.
    assert!(backend.sessions.lock().get(&session_id).is_none());
    {
        let state = backend.task_state.lock();
        let session = state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .expect("the task shell persists for clients");
        assert!(!session.has_started());
    }
    assert!(
        !root
            .join("repo")
            .parent()
            .unwrap()
            .join("worktrees")
            .exists(),
        "a queued ticket must not create worktrees"
    );
    let status = backend
        .resource_broker()
        .unwrap()
        .operate(
            Uuid::new_v4(),
            waku_protocol::resources::ResourceOperation::Status { id: None },
        )
        .unwrap();
    assert_eq!(
        status
            .reservations
            .iter()
            .filter(|reservation| reservation.granted_at.is_some() && !reservation.released)
            .count(),
        1
    );

    // Freeing the pool dispatches the head — here the launch fails on
    // the missing binary and the employee expires with the blocker the
    // finish report carries.
    let supervisor_capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        boss,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(supervisor_capture.clone()),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.clone(),
        },
    );
    backend
        .resource_broker()
        .unwrap()
        .release_admission(held_task, held);
    backend.run_summon_scheduler();
    let employee = backend.boss.employee(session_id).unwrap();
    assert!(employee.expired());
    assert!(
        employee
            .blocker
            .as_deref()
            .is_some_and(|note| note.contains("Employee launch failed"))
    );
    let reports = supervisor_capture.prompts.lock();
    assert_eq!(reports.len(), 1);
    assert!(reports[0].contains("Employee launch failed"));
    assert!(!reports[0].contains("has started working"));
    drop(reports);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// Archiving a queued employee's task cancels its ticket — the next
/// dispatch pass expires the record instead of launching a runtime for
/// a session the user already put away.
#[test]
fn archiving_a_queued_employee_drops_its_ticket() {
    use waku_protocol::boss::{BossResult, EmployeeLifecycle, ExpiryCause};
    let root = std::env::temp_dir().join(format!("summon-archived-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    let (_held_task, _held) = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");

    let BossResult::Summoned {
        session_id, state, ..
    } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "queued job",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .expect("at capacity the summon must still be accepted")
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);

    let mut shell = backend
        .task_state
        .lock()
        .sessions
        .iter()
        .find(|session| session.id == session_id)
        .unwrap()
        .clone();
    assert!(!shell.has_started());
    shell.updated_at += 1;
    shell.archived_at = Some(shell.updated_at);
    backend
        .handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id: Uuid::nil(),
                runtime_id: Uuid::nil(),
                command: Command::SaveTaskState {
                    projects: Vec::new(),
                    live_session_ids: vec![session_id],
                    sessions: vec![shell],
                    session_tails: Vec::new(),
                },
            },
            EventSink::detached(),
            None,
        )
        .unwrap();
    assert!(
        backend
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .unwrap()
            .archived_at
            .is_some()
    );
    backend.run_summon_scheduler();
    let employee = backend.boss.employee(session_id).unwrap();
    assert!(employee.expired());
    assert_eq!(
        employee.expiry.as_ref().map(|expiry| expiry.cause),
        Some(ExpiryCause::Stopped)
    );
    assert!(backend.boss.queued_heads().is_empty());
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// An archive flag lives on the memory-only shell — a restart drops it
/// with the session row. The roster record carries the stop instead, so
/// recovery expires the ticket rather than reconstructing and launching
/// work the owner already put away.
#[test]
fn an_archived_queued_employee_stays_expired_after_restart() {
    use waku_protocol::boss::{BossResult, EmployeeLifecycle, ExpiryCause};
    let root = std::env::temp_dir().join(format!("summon-archived-restart-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    let (held_task, held) = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");
    let BossResult::Summoned {
        session_id, state, ..
    } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "queued job",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .expect("at capacity the summon must still be accepted")
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);
    // Free the model slot before the restart — capacity is no longer what
    // keeps this ticket queued; only the recorded stop can be.
    backend
        .resource_broker()
        .unwrap()
        .release_admission(held_task, held);
    backend.archive_sessions(&[session_id]).unwrap();
    drop(backend);

    let backend = reopen_backend(&root);
    *backend.broker_root.lock() = Some(root.join("broker"));
    backend.run_summon_scheduler();
    let employee = backend.boss.employee(session_id).unwrap();
    assert!(employee.expired());
    assert_eq!(
        employee.expiry.as_ref().map(|expiry| expiry.cause),
        Some(ExpiryCause::Stopped)
    );
    assert!(backend.boss.queued_heads().is_empty());
    // Any surviving row stays archived — the stop never reads as a shell
    // worth dispatching.
    assert!(
        backend
            .task_state
            .lock()
            .sessions
            .iter()
            .all(|session| session.id != session_id || session.archived_at.is_some()),
        "an archived ticket's shell must not be reconstructed live"
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// A supervisor stop is durable intent, not a pass artifact — the queued
/// ticket expires at the control and a restart replays nothing.
#[test]
fn a_stopped_queued_employee_stays_expired_after_restart() {
    use waku_protocol::boss::{
        BossOperation, BossResult, EmployeeControl, EmployeeLifecycle, ExpiryCause,
    };
    let root = std::env::temp_dir().join(format!("summon-stopped-restart-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    let (held_task, held) = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");
    let BossResult::Summoned {
        session_id, state, ..
    } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "queued job",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .expect("at capacity the summon must still be accepted")
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);
    backend
        .resource_broker()
        .unwrap()
        .release_admission(held_task, held);
    // The sidebar can list a pending employee without a session shell.
    // Cancellation must still remove its durable admission ticket.
    backend.remove_session_shell(session_id);
    assert!(
        backend
            .task_state
            .lock()
            .sessions
            .iter()
            .all(|session| session.id != session_id)
    );
    backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id,
                action: EmployeeControl::Stop,
            },
            &EventSink::detached(),
        )
        .unwrap();
    assert!(backend.boss.employee(session_id).unwrap().expired());
    drop(backend);

    let backend = reopen_backend(&root);
    *backend.broker_root.lock() = Some(root.join("broker"));
    backend.run_summon_scheduler();
    let employee = backend.boss.employee(session_id).unwrap();
    assert!(employee.expired());
    assert_eq!(
        employee.expiry.as_ref().map(|expiry| expiry.cause),
        Some(ExpiryCause::Stopped)
    );
    assert!(backend.boss.queued_heads().is_empty());
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// Removing a queued employee's task records cancellation before the row
/// leaves — a restart cannot reconstruct the memory-only shell.
#[test]
fn a_removed_queued_employee_stays_expired_after_restart() {
    use waku_protocol::boss::{BossResult, EmployeeLifecycle, ExpiryCause};
    let root = std::env::temp_dir().join(format!("summon-removed-restart-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    let (held_task, held) = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");
    let BossResult::Summoned {
        session_id, state, ..
    } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "queued job",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .expect("at capacity the summon must still be accepted")
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);
    let side_id = {
        let mut state = backend.task_state.lock();
        let mut side = AgentSession::new(state.projects[0].id, ProviderKind::Codex);
        side.side_chat_of = Some(session_id);
        let id = side.id;
        state.push_session(side);
        backend.task_store.save(&mut state).unwrap();
        id
    };
    let rewind = {
        let _state = backend.task_state.lock();
        backend.runtime_lifecycles.reserve_rewind(side_id).unwrap()
    };
    assert!(
        backend
            .remove_session(session_id)
            .unwrap_err()
            .to_string()
            .contains("rewinding")
    );
    assert_eq!(
        backend.boss.employee_lifecycle(session_id),
        Some(EmployeeLifecycle::Queued)
    );
    assert!(
        backend
            .task_state
            .lock()
            .sessions
            .iter()
            .any(|task| task.id == side_id)
    );
    drop(rewind);

    let removal = {
        let state = backend.task_state.lock();
        backend
            .runtime_lifecycles
            .reserve_task_removal(&state, session_id)
            .unwrap()
    };
    let error = backend
        .rewind_session_to_message(
            side_id,
            0,
            None,
            Uuid::nil(),
            &crate::server::RuntimeCancellation::default(),
        )
        .unwrap_err();
    assert!(error.to_string().contains("being removed"));
    drop(removal);
    backend
        .resource_broker()
        .unwrap()
        .release_admission(held_task, held);
    backend.remove_session(session_id).unwrap();
    assert!(backend.boss.employee(session_id).unwrap().expired());
    drop(backend);

    let backend = reopen_backend(&root);
    *backend.broker_root.lock() = Some(root.join("broker"));
    backend.run_summon_scheduler();
    let employee = backend.boss.employee(session_id).unwrap();
    assert!(employee.expired());
    assert_eq!(
        employee.expiry.as_ref().map(|expiry| expiry.cause),
        Some(ExpiryCause::Stopped)
    );
    assert!(backend.boss.queued_heads().is_empty());
    assert!(
        backend
            .task_state
            .lock()
            .sessions
            .iter()
            .all(|session| session.id != session_id)
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// A queued ticket whose project checkout is gone can never launch — the
/// pass ends it like an explicit removal instead of wedging on the lookup.
#[test]
fn a_queued_ticket_expires_when_its_project_checkout_is_gone() {
    use waku_protocol::boss::{BossOperation, BossResult, EmployeeLifecycle, ExpiryCause};
    let root = std::env::temp_dir().join(format!("summon-gone-project-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    let (held_task, held) = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");
    let repo2 = root.join("repo2");
    std::fs::create_dir_all(&repo2).unwrap();
    let mut op = summon_op(
        &backend,
        &root,
        "queued job",
        ProviderKind::Codex,
        Some("gpt-5.5"),
    );
    if let BossOperation::Summon { project, .. } = &mut op {
        *project = repo2.display().to_string();
    }
    let BossResult::Summoned {
        session_id, state, ..
    } = backend
        .handle_boss_operation(Some(boss), op, &EventSink::detached())
        .expect("at capacity the summon must still be accepted")
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);
    backend
        .resource_broker()
        .unwrap()
        .release_admission(held_task, held);
    std::fs::remove_dir_all(&repo2).unwrap();
    drop(backend);

    let backend = reopen_backend(&root);
    *backend.broker_root.lock() = Some(root.join("broker"));
    backend.run_summon_scheduler();
    let employee = backend.boss.employee(session_id).unwrap();
    assert!(employee.expired());
    assert_eq!(
        employee.expiry.as_ref().map(|expiry| expiry.cause),
        Some(ExpiryCause::Stopped)
    );
    assert!(backend.boss.queued_heads().is_empty());
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// The mirror of the stop cases: a queued ticket nobody touched replays
/// its durable identity — the pass reconstructs the memory-only shell and
/// lands the same Working observation it owed before the restart.
// Host resource supervision is Unix-only; the admission path bails elsewhere.
#[cfg(unix)]
#[test]
fn a_queued_ticket_dispatches_after_restart() {
    use waku_protocol::boss::{BossResult, EmployeeLifecycle};
    let root = std::env::temp_dir().join(format!("summon-restart-dispatch-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    let (held_task, held) = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");
    let mut operation = summon_op(
        &backend,
        &root,
        "queued job",
        ProviderKind::Codex,
        Some("gpt-5.5"),
    );
    let BossOperation::Summon { service_tier, .. } = &mut operation else {
        unreachable!();
    };
    *service_tier = Some("fast".into());
    let BossResult::Summoned {
        session_id, state, ..
    } = backend
        .handle_boss_operation(Some(boss), operation, &EventSink::detached())
        .expect("at capacity the summon must still be accepted")
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);
    backend
        .resource_broker()
        .unwrap()
        .release_admission(held_task, held);
    drop(backend);

    let mut backend = reopen_backend(&root);
    backend.remove_session_shell(session_id);
    backend.runtime_test_start = Some(Arc::new(|_, options, _| {
        assert_eq!(options.service_tier.as_deref(), Some("fast"));
        Ok(DriverHandle::from_control(Arc::new(
            CaptureDriver::default(),
        )))
    }));
    *backend.broker_root.lock() = Some(root.join("broker"));
    backend.run_summon_scheduler();
    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Working);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// Failed siblings permit a repair finisher to reach resource admission.
/// Broker failure and daemon recovery retain the same durable ticket, and
/// the next scheduler pass retries without a prompt or ticket edit.
// Host resource supervision is Unix-only; the admission path bails elsewhere.
#[cfg(unix)]
#[test]
fn a_repair_finisher_retries_broker_admission_after_restart() {
    use waku_protocol::boss::{AdmissionBlocker, BossOperation, BossResult, EmployeeLifecycle};
    let root = std::env::temp_dir().join(format!("summon-repair-retry-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    let outcome = backend
        .boss
        .create_outcome(None, "Repair failed work", "verified repair")
        .unwrap();
    let mut worker_op = summon_op(
        &backend,
        &root,
        "failed sibling",
        ProviderKind::Codex,
        Some("gpt-5.5"),
    );
    if let BossOperation::Summon { outcome_id, .. } = &mut worker_op {
        *outcome_id = Some(outcome.id);
    }
    assert!(
        backend
            .handle_boss_operation(Some(boss), worker_op, &EventSink::detached())
            .is_err()
    );
    let worker = backend
        .boss
        .document()
        .employees
        .into_iter()
        .find(|employee| employee.job_title == "failed sibling")
        .unwrap();
    assert!(worker.expired());
    assert!(!waku_protocol::boss::BossOutcome::assignment_succeeded(
        &worker
    ));

    // A file in place of the broker directory deterministically fails I/O.
    let unavailable = root.join("unavailable-broker");
    std::fs::write(&unavailable, "unavailable").unwrap();
    *backend.broker_root.lock() = Some(unavailable.clone());
    let mut finisher_op = summon_op(
        &backend,
        &root,
        "repair finisher",
        ProviderKind::Codex,
        Some("gpt-5.5"),
    );
    if let BossOperation::Summon {
        outcome_id,
        finishes_outcome,
        ..
    } = &mut finisher_op
    {
        *outcome_id = Some(outcome.id);
        *finishes_outcome = true;
    }
    let BossResult::Summoned {
        session_id, state, ..
    } = backend
        .handle_boss_operation(Some(boss), finisher_op, &EventSink::detached())
        .unwrap()
    else {
        panic!("expected queued summon")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);
    let employee = backend.boss.employee(session_id).unwrap();
    let ticket = employee.ticket.unwrap();
    assert!(matches!(
        ticket.blocked_by.as_slice(),
        [AdmissionBlocker::HostResources { .. }]
    ));
    drop(backend);

    let backend = reopen_backend(&root);
    *backend.broker_root.lock() = Some(unavailable.clone());
    backend.run_summon_scheduler();
    assert_eq!(
        backend.boss.employee(session_id).unwrap().lifecycle(),
        EmployeeLifecycle::Queued
    );
    std::fs::remove_file(&unavailable).unwrap();
    backend.run_summon_scheduler();
    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Working);
    let recovered = employee.ticket.unwrap();
    assert_eq!(recovered.generation, ticket.generation);
    assert_eq!(recovered.sequence, ticket.sequence);
    assert!(recovered.blocked_by.is_empty());
    assert!(recovered.reservation.is_some());
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// A queued ticket holds on the unresolved Employee base instead of
/// dispatching under a guessed persona, and the human's recorded pick
/// releases it into the normal launch path.
#[test]
fn a_queued_employee_holds_until_the_human_chooses_the_employee_base() {
    use waku_protocol::boss::{
        AdmissionBlocker, BossOperation, BossResult, EmployeeLifecycle, PersonaDefaultAction,
    };
    let root = std::env::temp_dir().join(format!("summon-base-hold-{}", Uuid::new_v4()));
    let (mut backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    let (held_task, held) = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");
    let BossResult::Summoned {
        session_id, state, ..
    } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "queued job",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .expect("a valid summon is accepted")
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);

    // Rewrite the document the way an ambiguous legacy install reads:
    // no canonical marker, and two candidates whose text identifies
    // neither.
    let path = root.join("boss/boss.json");
    let mut doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let object = doc.as_object_mut().unwrap();
    object.remove("employeePersonaId");
    let personas = object["personas"].as_array_mut().unwrap();
    personas[0]["markdown"] = serde_json::json!("Custom helper policy.");
    let mut extra = personas[0].clone();
    extra["id"] = serde_json::json!(Uuid::new_v4());
    extra["name"] = serde_json::json!("Reviewer");
    extra["markdown"] = serde_json::json!("Reviewer scope only.");
    personas.push(extra);
    std::fs::write(&path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
    backend.boss = Arc::new(crate::boss::BossService::open(root.join("boss")).unwrap());
    assert!(backend.boss.document().employee_persona_id.is_none());

    // Fresh summons fail outright and the queued ticket holds with the
    // human-facing wait reason rather than launching degraded.
    assert!(
        backend
            .handle_boss_operation(
                Some(boss),
                summon_op(&backend, &root, "blocked job", ProviderKind::Codex, None),
                &EventSink::detached(),
            )
            .is_err()
    );
    backend
        .resource_broker()
        .unwrap()
        .release_admission(held_task, held);
    backend.run_summon_scheduler();
    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Queued);
    assert!(
        employee.ticket.as_ref().is_some_and(|ticket| ticket
            .blocked_by
            .iter()
            .any(|blocker| matches!(blocker, AdmissionBlocker::EmployeeBase { .. }))),
        "expected the base-choice wait reason: {:?}",
        employee.ticket.as_ref().map(|ticket| &ticket.blocked_by)
    );

    // The human's pick clears the hold — the choice itself wakes the
    // scheduler, which dispatches into the fixture's deterministic
    // launch failure, same as any ticket.
    let base_id = backend.boss.document().personas[0].id;
    backend
        .handle_boss_operation(
            None,
            BossOperation::PersonaDefault {
                action: PersonaDefaultAction::ChooseEmployeeBase {
                    persona_id: base_id,
                },
            },
            &EventSink::detached(),
        )
        .unwrap();
    let employee = backend.boss.employee(session_id).unwrap();
    assert!(employee.expired(), "the choice released the queued ticket");
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// A queued ticket's unstarted task shell is what the roster click
/// selects — the catalog must project it even though no turn ran.
/// Unstarted rows the boss does not manage stay excluded: they are
/// client drafts, not selectable surfaces.
#[test]
fn the_task_catalog_projects_a_queued_employees_shell() {
    use waku_protocol::boss::{BossResult, EmployeeLifecycle};
    let root = std::env::temp_dir().join(format!("summon-catalog-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    let (_held_task, _held) = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");

    let BossResult::Summoned {
        session_id, state, ..
    } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "queued job",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .expect("at capacity the summon must still be accepted")
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);

    // A client-side draft has no business in the catalog — push one
    // straight into the store so the projection must prove it skipped
    // the unmanaged row while keeping the employee shell.
    let mut draft = AgentSession::new(
        backend.task_state.lock().sessions[0].project_id,
        ProviderKind::Codex,
    );
    draft.id = Uuid::new_v4();
    let draft_id = draft.id;
    {
        let mut state = backend.task_state.lock();
        state.push_session(draft);
        backend.task_store.save(&mut state).unwrap();
    }

    let response = backend
        .handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id: Uuid::nil(),
                runtime_id: Uuid::nil(),
                command: Command::LoadTaskState,
            },
            EventSink::detached(),
            None,
        )
        .unwrap();
    let ResponsePayload::TaskState { sessions, .. } = response else {
        panic!("expected catalog")
    };
    let shell = sessions
        .iter()
        .find(|session| session.id == session_id)
        .expect("a queued employee's shell belongs in the catalog");
    assert!(!shell.detail_loaded);
    assert!(
        !sessions.iter().any(|session| session.id == draft_id),
        "an unmanaged unstarted draft must not project"
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// Same-priority queued tickets attempt in sequence order, which the
/// broker ledger's grant order records directly.
#[test]
fn queued_tickets_dispatch_fifo_once_capacity_frees() {
    use waku_protocol::boss::{BossResult, EmployeeLifecycle};
    let root = std::env::temp_dir().join(format!("summon-fifo-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    let (held_task, held) = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");

    let summon = |job: &str| {
        let BossResult::Summoned {
            session_id, state, ..
        } = backend
            .handle_boss_operation(
                Some(boss),
                summon_op(&backend, &root, job, ProviderKind::Codex, Some("gpt-5.5")),
                &EventSink::detached(),
            )
            .unwrap()
        else {
            panic!("expected a summoned result")
        };
        assert_eq!(state, EmployeeLifecycle::Queued);
        session_id
    };
    let first = summon("first");
    let second = summon("second");
    assert_eq!(
        backend.boss.queue_position(second),
        Some(2),
        "the second ticket waits behind the first"
    );
    // Both queued tickets are considered in admission order.
    let heads: Vec<Uuid> = backend
        .boss
        .queued_heads()
        .iter()
        .map(|entry| entry.session_id)
        .collect();
    assert_eq!(heads, vec![first, second]);

    backend
        .resource_broker()
        .unwrap()
        .release_admission(held_task, held);
    backend.run_summon_scheduler();
    // With the pool free both dispatched in turn and expired on the
    // missing binary.
    assert!(backend.boss.employee(first).unwrap().expired());
    assert!(backend.boss.employee(second).unwrap().expired());
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// `startNow` on a queued ticket is a flag plus an ordinary dispatch
/// attempt: the ticket spends the pool's burst headroom and a prompt
/// parked while queued still rides the same launch envelope — never a
/// parallel spawn. A stale press afterward resolves the settled state
/// instead of erroring or dispatching again.
// Host resource supervision is Unix-only; the admission path bails elsewhere.
#[cfg(unix)]
#[test]
fn start_now_dispatches_a_queued_ticket_through_burst_headroom() {
    use waku_protocol::boss::{
        AdmissionBlocker, BossOperation, BossResult, EmployeeControl, EmployeeLifecycle,
    };
    let root = std::env::temp_dir().join(format!("summon-startnow-{}", Uuid::new_v4()));
    let (mut backend, boss) = summon_test_backend(&root);
    // live 1 of hard 2 with one slot held — ordinary admission reads
    // full while the burst half still has room.
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 2);
    let (_held_task, _held) = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");
    let BossResult::Summoned {
        session_id,
        state,
        admission,
    } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "queued job",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);
    assert!(
        admission.as_ref().is_some_and(|admission| admission
            .blocked_by
            .iter()
            .any(|blocker| matches!(blocker, AdmissionBlocker::ModelLimit { used: 1, limit: 1 }))),
        "the ticket should report the full live pool: {:?}",
        admission
    );

    // A prompt parked while queued survives the force flag untouched.
    backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id,
                action: EmployeeControl::Prompt {
                    prompt: "parked follow-up".into(),
                    delivery: None,
                },
            },
            &EventSink::detached(),
        )
        .unwrap();
    let ticket = backend.boss.employee(session_id).unwrap().ticket.unwrap();
    assert_eq!(ticket.pending_prompts, ["parked follow-up".to_string()]);

    // A working launch: the hook counts dispatches so a duplicate spawn
    // would show up as a second entry.
    let launches = Arc::new(Mutex::new(0usize));
    let counting = launches.clone();
    backend.set_daemon_address("http://127.0.0.1:1".into());
    backend.runtime_test_cli = Some("/usr/bin/true".into());
    backend.runtime_test_start = Some(Arc::new(move |_, _, _| {
        *counting.lock() += 1;
        Ok(DriverHandle::from_control(Arc::new(
            CaptureDriver::default(),
        )))
    }));
    let mut daemon_settings = backend.settings.get();
    daemon_settings
        .provider_binary_overrides
        .insert(ProviderKind::Codex, stub_binary(&root, "codex-stub"));
    backend.settings.replace(daemon_settings).unwrap();

    let result = backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id,
                action: EmployeeControl::StartNow,
            },
            &EventSink::detached(),
        )
        .unwrap();
    // Dispatch ran on the burst claim — one launch, settled working.
    let BossResult::Summoned { state, .. } = result else {
        panic!("startNow answers with the employee's settled state")
    };
    assert_eq!(state, EmployeeLifecycle::Working);
    assert_eq!(*launches.lock(), 1);

    // A stale press resolves the settled state — no error, and no second
    // dispatch: the generation CAS already settled this ticket.
    let result = backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id,
                action: EmployeeControl::StartNow,
            },
            &EventSink::detached(),
        )
        .unwrap();
    let BossResult::Summoned { state, .. } = result else {
        panic!("startNow answers with the employee's settled state")
    };
    assert_eq!(state, EmployeeLifecycle::Working);
    assert_eq!(*launches.lock(), 1, "repeat presses cannot double-dispatch");
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// A committed force flag orders its ticket ahead of every other queued
/// ticket, yet the hard cap still binds: at a saturated lane the press
/// reports the truthful wait reason, and a second press is the same
/// committed intent rather than a second dispatch.
// Host resource supervision is Unix-only; the admission path bails elsewhere.
#[cfg(unix)]
#[test]
fn start_now_takes_the_queue_head_but_never_crosses_the_hard_cap() {
    use waku_protocol::boss::{
        AdmissionBlocker, BossOperation, BossResult, EmployeeControl, EmployeeLifecycle,
    };
    let root = std::env::temp_dir().join(format!("summon-startnow-cap-{}", Uuid::new_v4()));
    let (mut backend, boss) = summon_test_backend(&root);
    // One slot total, and it is held — no headroom for burst either.
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    let (held_task, held) = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");
    // Launches succeed, so a dispatched ticket lands Working instead of
    // expiring on the fixture's missing binary.
    backend.set_daemon_address("http://127.0.0.1:1".into());
    backend.runtime_test_cli = Some("/usr/bin/true".into());
    backend.runtime_test_start = Some(Arc::new(|_, _, _| {
        Ok(DriverHandle::from_control(Arc::new(
            CaptureDriver::default(),
        )))
    }));
    let mut daemon_settings = backend.settings.get();
    daemon_settings
        .provider_binary_overrides
        .insert(ProviderKind::Codex, stub_binary(&root, "codex-stub"));
    backend.settings.replace(daemon_settings).unwrap();
    let summon = |job: &str| {
        let BossResult::Summoned {
            session_id, state, ..
        } = backend
            .handle_boss_operation(
                Some(boss),
                summon_op(&backend, &root, job, ProviderKind::Codex, Some("gpt-5.5")),
                &EventSink::detached(),
            )
            .unwrap()
        else {
            panic!("expected a summoned result")
        };
        assert_eq!(state, EmployeeLifecycle::Queued);
        session_id
    };
    let first = summon("first");
    let second = summon("second");

    let start_now = |session_id| {
        backend
            .handle_boss_operation(
                Some(boss),
                BossOperation::Control {
                    session_id,
                    action: EmployeeControl::StartNow,
                },
                &EventSink::detached(),
            )
            .unwrap()
    };

    // The force flag commits and the ticket jumps to the head, but the
    // saturated lane keeps it queued with the truthful reason.
    let result = start_now(second);
    let BossResult::Summoned {
        state, admission, ..
    } = result
    else {
        panic!("startNow answers with the employee's settled state")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);
    let admission = admission.expect("a queued result carries its admission");
    assert!(
        admission.force_start,
        "the committed flag reports to clients"
    );
    assert!(
        admission
            .blocked_by
            .iter()
            .any(|blocker| matches!(blocker, AdmissionBlocker::ModelLimit { used: 1, limit: 1 })),
        "hard cap still reports as the wait reason: {:?}",
        admission.blocked_by
    );
    let heads: Vec<Uuid> = backend
        .boss
        .queued_heads()
        .iter()
        .map(|entry| entry.session_id)
        .collect();
    assert_eq!(heads, vec![second, first], "the flag takes the head");

    // Repeats re-commit the same flag — harmless, no error, no dispatch.
    let result = start_now(second);
    assert!(matches!(
        result,
        BossResult::Summoned {
            state: EmployeeLifecycle::Queued,
            ..
        }
    ));

    // Capacity frees: the flagged ticket dispatches first even though it
    // queued second — and with its grant filling the lane, the unforced
    // ticket stays queued on the truthful reason.
    backend
        .resource_broker()
        .unwrap()
        .release_admission(held_task, held);
    backend.run_summon_scheduler();
    assert_eq!(
        backend.boss.employee(second).unwrap().lifecycle(),
        EmployeeLifecycle::Working,
        "the forced ticket won the freed slot"
    );
    let first_employee = backend.boss.employee(first).unwrap();
    assert_eq!(first_employee.lifecycle(), EmployeeLifecycle::Queued);
    assert!(
        first_employee.ticket.as_ref().is_some_and(|ticket| ticket
            .blocked_by
            .iter()
            .any(|blocker| matches!(blocker, AdmissionBlocker::ModelLimit { used: 1, limit: 1 }))),
        "the unforced ticket reports the saturated lane: {:?}",
        first_employee
            .ticket
            .as_ref()
            .map(|ticket| &ticket.blocked_by)
    );

    // The forced press on the still-blocked sibling keeps it waiting —
    // the flag asks, the cap decides.
    let result = start_now(first);
    assert!(matches!(
        result,
        BossResult::Summoned {
            state: EmployeeLifecycle::Queued,
            ..
        }
    ));
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// Held host resources are never stolen: a forced ticket claiming an
/// occupied set stays queued on the physical-capacity reason, the flag
/// persists through a daemon restart, and once the hold lifts the flag
/// still drives the burst admission the restart owed it.
// Host resource supervision is Unix-only; the admission path bails elsewhere.
#[cfg(unix)]
#[test]
fn start_now_flag_survives_restart_and_never_steals_held_resources() {
    use waku_protocol::boss::{
        AdmissionBlocker, BossOperation, BossResult, EmployeeControl, EmployeeLifecycle,
    };
    use waku_protocol::resources::{ResourceOperation, ResourceSet};
    let root = std::env::temp_dir().join(format!("summon-startnow-restart-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    // The model lane reads full at live but has burst headroom, and the
    // one native-build slot is held — two independent holds to clear.
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 2);
    let (_held_task, _held_slot) = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");
    let build_holder = Uuid::new_v4();
    let held_build = backend
        .resource_broker()
        .unwrap()
        .operate(
            build_holder,
            ResourceOperation::Acquire {
                resources: ResourceSet {
                    native_builds: 1,
                    ..Default::default()
                },
                purpose: "fixture build".into(),
                holder_pid: std::process::id(),
                wait_seconds: 60,
                parent: None,
            },
        )
        .unwrap()
        .request_id
        .unwrap();
    let BossResult::Summoned {
        session_id, state, ..
    } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "resourced job",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);
    backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id,
                action: EmployeeControl::SetResources {
                    resources: ResourceSet {
                        native_builds: 1,
                        ..Default::default()
                    },
                },
            },
            &EventSink::detached(),
        )
        .unwrap();

    // Force commits the flag but the held build slot keeps the ticket
    // queued — occupied capacity is a physical fact, not queue order.
    let result = backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id,
                action: EmployeeControl::StartNow,
            },
            &EventSink::detached(),
        )
        .unwrap();
    let BossResult::Summoned {
        state, admission, ..
    } = result
    else {
        panic!("startNow answers with the employee's settled state")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);
    let admission = admission.expect("a queued result carries its admission");
    assert!(admission.force_start);
    assert!(
        admission
            .blocked_by
            .iter()
            .any(|blocker| matches!(blocker, AdmissionBlocker::HostResources { .. })),
        "the held build slot stays the wait reason: {:?}",
        admission.blocked_by
    );
    drop(backend);

    // Restart: the ticket — flag included — is durable state.
    let backend = reopen_backend(&root);
    *backend.broker_root.lock() = Some(root.join("broker"));
    backend.run_summon_scheduler();
    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Queued);
    assert!(
        employee
            .ticket
            .as_ref()
            .is_some_and(|ticket| ticket.force_start),
        "the restart must not drop the committed force intent"
    );

    // Freeing the build slot dispatches through the flag's burst claim —
    // the model lane still reads full for an unforced ticket.
    backend
        .resource_broker()
        .unwrap()
        .operate(build_holder, ResourceOperation::Release { id: held_build })
        .unwrap();
    backend.run_summon_scheduler();
    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Working);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// A queued ticket under the memory guard's pause fence reports the
/// fence as its wait reason instead of hanging blank — the scheduler
/// itself never clears a review fence, so a boss press keeps it. The
/// human's `startNow` is the explicit continue the pause exists to wait
/// for: it clears the fence, then the committed flag drives the same
/// dispatch every press gets.
// Host resource supervision is Unix-only; the admission path bails elsewhere.
#[cfg(unix)]
#[test]
fn start_now_clears_the_memory_guard_pause_for_the_human() {
    use waku_protocol::boss::{
        AdmissionBlocker, BossOperation, BossResult, EmployeeControl, EmployeeLifecycle,
    };
    let root = std::env::temp_dir().join(format!("summon-startnow-pause-{}", Uuid::new_v4()));
    let (mut backend, boss) = summon_test_backend(&root);
    // No live headroom, burst room to spare: the ticket queues on the
    // model cap and a forced admission spends the burst slot.
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 2);
    // Launches succeed, so a dispatched ticket lands Working instead of
    // expiring on the fixture's missing binary.
    backend.set_daemon_address("http://127.0.0.1:1".into());
    backend.runtime_test_cli = Some("/usr/bin/true".into());
    let launches = Arc::new(Mutex::new(0usize));
    let counting = launches.clone();
    backend.runtime_test_start = Some(Arc::new(move |_, _, _| {
        *counting.lock() += 1;
        Ok(DriverHandle::from_control(Arc::new(
            CaptureDriver::default(),
        )))
    }));
    let mut daemon_settings = backend.settings.get();
    daemon_settings
        .provider_binary_overrides
        .insert(ProviderKind::Codex, stub_binary(&root, "codex-stub"));
    backend.settings.replace(daemon_settings).unwrap();
    let BossResult::Summoned {
        session_id, state, ..
    } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "paused job",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);

    // The containment's settled state — paused, no stop in flight.
    backend.memory_guard.pause_for_test(session_id);

    // A scheduler pass reports the fence as the ticket's wait reason
    // rather than skipping it blank.
    backend.run_summon_scheduler();
    let ticket = backend.boss.employee(session_id).unwrap().ticket.unwrap();
    assert!(
        ticket.blocked_by.iter().any(|blocker| matches!(
            blocker,
            AdmissionBlocker::HostResources { detail } if detail.contains("paused")
        )),
        "the pause reports as the wait reason: {:?}",
        ticket.blocked_by
    );

    // A boss press keeps the fence — only the human's explicit continue
    // clears it — and the settled reply carries the same reason.
    let result = backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id,
                action: EmployeeControl::StartNow,
            },
            &EventSink::detached(),
        )
        .unwrap();
    let BossResult::Summoned {
        state, admission, ..
    } = result
    else {
        panic!("startNow answers with the employee's settled state")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);
    assert!(backend.memory_guard.paused(session_id));
    let admission = admission.expect("a queued result carries its admission");
    assert!(
        admission.blocked_by.iter().any(|blocker| matches!(
            blocker,
            AdmissionBlocker::HostResources { detail } if detail.contains("paused")
        )),
        "the kept fence reports as the wait reason: {:?}",
        admission.blocked_by
    );
    assert_eq!(*launches.lock(), 0);

    // The human's press clears the fence and dispatches in one motion —
    // the committed flag spends the burst slot the same as any startNow.
    let result = backend
        .handle_boss_operation(
            None,
            BossOperation::Control {
                session_id,
                action: EmployeeControl::StartNow,
            },
            &EventSink::detached(),
        )
        .unwrap();
    let BossResult::Summoned { state, .. } = result else {
        panic!("startNow answers with the employee's settled state")
    };
    assert_eq!(state, EmployeeLifecycle::Working);
    assert!(!backend.memory_guard.paused(session_id));
    assert_eq!(*launches.lock(), 1);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// `setResources` rewrites a queued ticket in place: the next
/// admission attempt must satisfy the declared host set, so a ticket
/// that would have dispatched on the freed model slot keeps waiting
/// until the claimed capacity is also free.
// Host resource supervision is Unix-only; the admission path bails elsewhere.
#[cfg(unix)]
#[test]
fn set_resources_on_a_queued_ticket_changes_its_admission() {
    use waku_protocol::boss::{
        AdmissionBlocker, BossOperation, BossResult, EmployeeControl, EmployeeLifecycle,
    };
    use waku_protocol::resources::{ResourceOperation, ResourceSet};
    let root = std::env::temp_dir().join(format!("summon-setres-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    let (held_task, held) = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");
    // Occupy the host's single native-build slot so the edited set
    // cannot grant the moment the model pool frees.
    let build_holder = Uuid::new_v4();
    let held_build = backend
        .resource_broker()
        .unwrap()
        .operate(
            build_holder,
            ResourceOperation::Acquire {
                resources: ResourceSet {
                    native_builds: 1,
                    ..Default::default()
                },
                purpose: "fixture build".into(),
                holder_pid: std::process::id(),
                wait_seconds: 60,
                parent: None,
            },
        )
        .unwrap()
        .request_id
        .unwrap();

    let BossResult::Summoned {
        session_id, state, ..
    } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "resourced job",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);

    let result = backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id,
                action: EmployeeControl::SetResources {
                    resources: ResourceSet {
                        native_builds: 1,
                        ..Default::default()
                    },
                },
            },
            &EventSink::detached(),
        )
        .unwrap();
    assert!(matches!(result, BossResult::Saved));
    let ticket = backend.boss.employee(session_id).unwrap().ticket.unwrap();
    assert_eq!(ticket.resources.native_builds, 1);

    // The freed model slot no longer suffices — admission now also
    // waits on the claimed build capacity.
    backend
        .resource_broker()
        .unwrap()
        .release_admission(held_task, held);
    backend.run_summon_scheduler();
    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Queued);
    let ticket = employee.ticket.clone().unwrap();
    assert!(
        ticket
            .blocked_by
            .iter()
            .any(|blocker| matches!(blocker, AdmissionBlocker::HostResources { .. })),
        "expected host capacity as the wait reason: {:?}",
        ticket.blocked_by
    );

    // Once the host set frees, admission proceeds — the fixture's
    // missing binary expires the launch like any dispatch.
    backend
        .resource_broker()
        .unwrap()
        .operate(build_holder, ResourceOperation::Release { id: held_build })
        .unwrap();
    backend.run_summon_scheduler();
    assert!(backend.boss.employee(session_id).unwrap().expired());
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// `setResources` on a working employee parks the new set on its
/// ticket: the record never leaves `working`, the held claims stand
/// until the new set grants, and the swap then releases the old
/// reservation atomically.
// Host resource supervision is Unix-only; the admission path bails elsewhere.
#[cfg(unix)]
#[test]
fn set_resources_on_a_working_employee_swaps_in_place() {
    use waku_protocol::boss::{
        AdmissionBlocker, BossOperation, BossResult, EmployeeControl, EmployeeLifecycle,
    };
    use waku_protocol::resources::{AdmissionClaim, ResourceOperation, ResourceSet};
    let root = std::env::temp_dir().join(format!("summon-swap-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 2);
    let _fixture_slot = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");

    // Walk a queued ticket to `working` the way the dispatch
    // notification fixture does — grant its reservation id by hand,
    // then settle the durable transitions. `allowBurst` is set on the
    // ticket so the parked update's claim re-qualifies under the
    // burst half of the pool the fixture occupies.
    let BossResult::Summoned {
        session_id, state, ..
    } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "swap job",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);
    assert!(
        backend
            .boss
            .reticket(session_id, |ticket| ticket.allow_burst = true)
            .unwrap()
    );
    let reservation = Uuid::from_u128(session_id.as_u128() ^ 1);
    let attempt = backend
        .resource_broker()
        .unwrap()
        .try_admission(
            session_id,
            reservation,
            ResourceSet::default(),
            "summon dispatch".into(),
            AdmissionClaim {
                daemon: backend.boss.document().identity.id,
                provider: ProviderKind::Codex.id().into(),
                model: "gpt-5.5".into(),
                // The fixture's slot is held — this grant spends the
                // pool's burst half.
                live_limit: 1,
                hard_cap: 2,
                allow_burst: true,
                skip_wait_order: false,
            },
        )
        .unwrap();
    assert!(attempt.granted);
    assert!(
        backend
            .boss
            .mark_dispatching(session_id, 1, Some(reservation), false)
            .unwrap()
    );
    assert!(backend.boss.mark_working(session_id, 1).unwrap());

    // Occupy the native-build slot so the parked update must wait.
    let build_holder = Uuid::new_v4();
    let held_build = backend
        .resource_broker()
        .unwrap()
        .operate(
            build_holder,
            ResourceOperation::Acquire {
                resources: ResourceSet {
                    native_builds: 1,
                    ..Default::default()
                },
                purpose: "fixture build".into(),
                holder_pid: std::process::id(),
                wait_seconds: 60,
                parent: None,
            },
        )
        .unwrap()
        .request_id
        .unwrap();

    let result = backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id,
                action: EmployeeControl::SetResources {
                    resources: ResourceSet {
                        native_builds: 1,
                        ..Default::default()
                    },
                },
            },
            &EventSink::detached(),
        )
        .unwrap();
    assert!(matches!(result, BossResult::Saved));

    // Nothing was re-admitted or torn down: still working, still the
    // old reservation and the old zero set — the parked update only
    // records intent plus its wait reason.
    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Working);
    let ticket = employee.ticket.clone().unwrap();
    assert_eq!(ticket.reservation, Some(reservation));
    assert_eq!(ticket.resources, ResourceSet::default());
    let pending_id = ticket.pending_reservation.expect("the update parked");
    assert_ne!(pending_id, reservation);
    assert_eq!(
        ticket
            .pending_resources
            .as_ref()
            .map(|set| set.native_builds),
        Some(1)
    );
    assert!(
        ticket
            .blocked_by
            .iter()
            .any(|blocker| matches!(blocker, AdmissionBlocker::HostResources { .. })),
        "the parked update carries its wait reason: {:?}",
        ticket.blocked_by
    );

    // Capacity frees: the next pass grants the new set, swaps the
    // ticket onto it, and releases the old claims — all while the
    // record never left `working`.
    backend
        .resource_broker()
        .unwrap()
        .operate(build_holder, ResourceOperation::Release { id: held_build })
        .unwrap();
    backend.run_summon_scheduler();
    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Working);
    let ticket = employee.ticket.clone().unwrap();
    assert_eq!(ticket.reservation, Some(pending_id));
    assert_eq!(ticket.resources.native_builds, 1);
    assert!(ticket.pending_resources.is_none());
    assert!(ticket.pending_reservation.is_none());
    assert!(ticket.blocked_by.is_empty());

    // The ledger agrees: the swapped-in reservation holds the new
    // set and the old one's claims are gone.
    let status = backend
        .resource_broker()
        .unwrap()
        .operate(Uuid::new_v4(), ResourceOperation::Status { id: None })
        .unwrap();
    let held: Vec<_> = status
        .reservations
        .iter()
        .filter(|r| r.task == session_id && r.granted_at.is_some() && !r.released)
        .collect();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].id, pending_id);
    assert_eq!(held[0].resources.native_builds, 1);

    // Naming the held set again parks nothing — it is already the
    // admission's set.
    backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id,
                action: EmployeeControl::SetResources {
                    resources: ResourceSet {
                        native_builds: 1,
                        ..Default::default()
                    },
                },
            },
            &EventSink::detached(),
        )
        .unwrap();
    let ticket = backend.boss.employee(session_id).unwrap().ticket.unwrap();
    assert!(ticket.pending_reservation.is_none());
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// A full model lane does not block a later ticket for a free model in
/// the same supervisor queue. The skipped ticket keeps its own reason.
#[test]
fn blocked_queue_ticket_does_not_stall_a_free_model_lane() {
    use waku_protocol::boss::{AdmissionBlocker, BossResult, EmployeeLifecycle};
    let root = std::env::temp_dir().join(format!("summon-lane-skip-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Devin, "swe-2", 1, 1);
    let (_held_task, _held) = hold_model_slot(&backend, ProviderKind::Devin, "swe-2");

    let summon = |job: &str, provider, model: &str| {
        let BossResult::Summoned { session_id, .. } = backend
            .handle_boss_operation(
                Some(boss),
                summon_op(&backend, &root, job, provider, Some(model)),
                &EventSink::detached(),
            )
            .unwrap()
        else {
            panic!("expected a summoned result")
        };
        session_id
    };
    let blocked = summon("blocked swe", ProviderKind::Devin, "swe-2");
    // The free model is admitted immediately, then the missing Codex
    // CLI makes launch fail. Its durable employee record proves it was
    // attempted despite the earlier blocked ticket.
    assert!(
        backend
            .handle_boss_operation(
                Some(boss),
                summon_op(
                    &backend,
                    &root,
                    "free luna",
                    ProviderKind::Codex,
                    Some("gpt-6-luna")
                ),
                &EventSink::detached(),
            )
            .is_err()
    );
    let later = backend
        .boss
        .document()
        .employees
        .into_iter()
        .find(|entry| entry.job_title == "free luna")
        .unwrap()
        .session_id;

    let blocked_employee = backend.boss.employee(blocked).unwrap();
    assert_eq!(blocked_employee.lifecycle(), EmployeeLifecycle::Queued);
    assert!(
        blocked_employee
            .ticket
            .as_ref()
            .unwrap()
            .blocked_by
            .iter()
            .any(|reason| matches!(reason, AdmissionBlocker::ModelLimit { used: 1, limit: 1 }))
    );
    assert!(backend.boss.employee(later).unwrap().expired());
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// Model caps key on the provider+model pair: a full codex pool does
/// not block a claude ticket.
#[test]
fn model_limits_key_on_the_provider_model_pair() {
    use waku_protocol::boss::{BossOperation, EmployeeLifecycle};
    let root = std::env::temp_dir().join(format!("summon-keys-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 0);

    let blocked = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "codex job",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap();
    let waku_protocol::boss::BossResult::Summoned {
        session_id,
        state,
        admission,
        ..
    } = blocked
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);
    assert!(admission.unwrap().blocked_by.iter().any(|blocker| matches!(
        blocker,
        waku_protocol::boss::AdmissionBlocker::ModelLimit { used: 0, limit: 0 }
    )));

    // The distinct free model is considered immediately and its
    // launch fails only because Claude Code is not installed.
    assert!(
        backend
            .handle_boss_operation(
                Some(boss),
                summon_op(&backend, &root, "claude job", ProviderKind::Claude, None),
                &EventSink::detached(),
            )
            .is_err()
    );
    let claude_id = backend
        .boss
        .document()
        .employees
        .into_iter()
        .find(|entry| entry.job_title == "claude job")
        .unwrap()
        .session_id;
    assert!(backend.boss.employee(claude_id).unwrap().expired());

    // The blocked Codex ticket remains queued until explicitly stopped.
    backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id,
                action: waku_protocol::boss::EmployeeControl::Stop,
            },
            &EventSink::detached(),
        )
        .unwrap();
    assert!(backend.boss.employee(claude_id).unwrap().expired());
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// `liveLimit` is the normal pool and `hardCap` opens only to summons
/// that explicitly ask for burst — and stops there.
#[test]
fn burst_admission_needs_the_flag_and_stops_at_hard_cap() {
    use waku_protocol::boss::{AdmissionBlocker, BossOperation, BossResult, EmployeeLifecycle};
    let root = std::env::temp_dir().join(format!("summon-burst-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 2);
    hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");
    let (held_task, held) = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");

    // The burst-flagged ticket is the head: its pool is the hard cap —
    // still full at two held slots.
    let mut op = summon_op(
        &backend,
        &root,
        "burst",
        ProviderKind::Codex,
        Some("gpt-5.5"),
    );
    if let BossOperation::Summon { allow_burst, .. } = &mut op {
        *allow_burst = true;
    }
    let BossResult::Summoned {
        session_id: burst_id,
        state,
        admission,
        ..
    } = backend
        .handle_boss_operation(Some(boss), op, &EventSink::detached())
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);
    assert!(
        admission
            .unwrap()
            .blocked_by
            .iter()
            .any(|blocker| matches!(blocker, AdmissionBlocker::ModelLimit { used: 2, limit: 2 }))
    );
    // Without the flag the ticket reports its own live cap, even
    // while the earlier burst ticket remains blocked at the hard cap.
    let waku_protocol::boss::BossResult::Summoned { admission, .. } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "plain",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    assert!(
        admission
            .unwrap()
            .blocked_by
            .iter()
            .any(|blocker| matches!(blocker, AdmissionBlocker::ModelLimit { used: 2, limit: 1 }))
    );

    // Free one slot: the burst head grants into the hard-cap half and
    // expires on launch; the plain ticket then reads its own live cap.
    backend
        .resource_broker()
        .unwrap()
        .release_admission(held_task, held);
    backend.run_summon_scheduler();
    assert!(backend.boss.employee(burst_id).unwrap().expired());
    let plain = backend.boss.queued_heads();
    assert_eq!(plain.len(), 1);
    assert!(
        plain[0]
            .ticket
            .as_ref()
            .unwrap()
            .blocked_by
            .iter()
            .any(|blocker| matches!(blocker, AdmissionBlocker::ModelLimit { used: 1, limit: 1 })),
        "the non-burst head reports the live pool: {:?}",
        plain[0].ticket.as_ref().unwrap().blocked_by
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// Queued employees take prompts into their durable envelope and stop
/// settles them without ever touching a reservation.
// Host resource supervision is Unix-only; the admission path bails elsewhere.
#[cfg(unix)]
#[test]
fn queued_employees_take_prompts_and_expire_without_claims() {
    use waku_protocol::boss::{BossOperation, EmployeeControl};
    let root = std::env::temp_dir().join(format!("summon-control-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");

    let waku_protocol::boss::BossResult::Summoned { session_id, .. } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "parked",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    let control = |action: EmployeeControl| {
        backend.handle_boss_operation(
            Some(boss),
            BossOperation::Control { session_id, action },
            &EventSink::detached(),
        )
    };
    control(EmployeeControl::Prompt {
        prompt: "also check the migrations".into(),
        delivery: Some(AgentPromptDelivery::Queue),
    })
    .unwrap();
    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(
        employee.ticket.as_ref().unwrap().pending_prompts,
        vec!["also check the migrations".to_owned()]
    );
    assert!(
        control(EmployeeControl::Steer {
            prompt: "nope".into(),
            job_title: None,
        })
        .is_err()
    );
    backend
        .boss
        .set_employee_goal(session_id, waku_protocol::boss::EmployeeGoal::Errand)
        .unwrap();
    control(EmployeeControl::Stop).unwrap();
    let employee = backend.boss.employee(session_id).unwrap();
    assert!(employee.expired());
    assert!(employee.cancelled);
    assert!(
        !backend.agent.has_queued(boss),
        "cancelling queued work must not enqueue a supervisor finish report"
    );
    let state = backend.task_state.lock();
    let supervisor = state
        .sessions
        .iter()
        .find(|session| session.id == boss)
        .unwrap();
    assert!(
        supervisor
            .messages
            .iter()
            .all(|message| message.report_trigger.is_none())
            && supervisor.queued_messages.is_empty(),
        "cancelling queued work must not start or mirror a supervisor finish report"
    );
    drop(state);
    assert!(backend.sessions.lock().get(&session_id).is_none());
    let status = backend
        .resource_broker()
        .unwrap()
        .operate(
            Uuid::new_v4(),
            waku_protocol::resources::ResourceOperation::Status { id: None },
        )
        .unwrap();
    assert_eq!(
        status
            .reservations
            .iter()
            .filter(|reservation| !reservation.released)
            .count(),
        1,
        "only the fixture slot remains — the cancelled ticket held nothing"
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// A queued `setModel` retickets into the destination pool: the
/// sequence is kept, and when the destination is itself full the
/// ticket waits under the new key.
#[test]
fn setmodel_on_a_queued_ticket_moves_its_admission_key() {
    use waku_protocol::boss::{
        AdmissionBlocker, BossOperation, EmployeeControl, EmployeeLifecycle,
    };
    let root = std::env::temp_dir().join(format!("summon-setmodel-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");

    let waku_protocol::boss::BossResult::Summoned { session_id, .. } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "rekey",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    let sequence = backend
        .boss
        .employee(session_id)
        .and_then(|employee| employee.ticket.map(|ticket| ticket.sequence))
        .unwrap();

    // Fill the claude pool too, so the reticket has somewhere
    // provably different to land.
    let claude_selection = backend
        .resolve_agent_task_selection(
            None,
            &AgentCreateSelection {
                provider: Some(ProviderKind::Claude),
                model: None,
                title: None,
                reasoning_effort: None,
                service_tier: None,
                context_window: None,
            },
            &root.join("repo"),
            "",
            false,
        )
        .unwrap();
    let claude_model = claude_selection
        .model
        .clone()
        .or_else(|| claude_selection.concrete_model.clone())
        .unwrap();
    hold_model_slot(&backend, ProviderKind::Claude, &claude_model);
    set_model_policy(&backend, ProviderKind::Claude, &claude_model, 1, 1);

    backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id,
                action: EmployeeControl::SetModel {
                    provider: ProviderKind::Claude,
                    model: claude_model.clone(),
                    reasoning_effort: None,
                },
            },
            &EventSink::detached(),
        )
        .unwrap();
    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Queued);
    let ticket = employee.ticket.as_ref().unwrap();
    assert_eq!(ticket.provider, ProviderKind::Claude);
    assert_eq!(ticket.model, claude_model);
    assert_eq!(ticket.sequence, sequence, "retickets keep their position");
    assert!(
        ticket
            .blocked_by
            .iter()
            .any(|blocker| matches!(blocker, AdmissionBlocker::ModelLimit { used: 1, limit: 1 })),
        "the destination pool reports its own wait reason"
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}
/// Exercise the real RPC/save/broadcast boundary; only the external provider
/// process is replaced. A stale client must never undo the admitted selection.
#[cfg(unix)]
#[test]
fn setmodel_selection_survives_stale_saves_broadcast_hydration_and_reload() {
    use crate::server::ServerOptions;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;
    use waku_client::DaemonClient;
    use waku_protocol::boss::{EmployeeControl, EmployeeLifecycle};

    let root = std::env::temp_dir().join(format!("selection-roundtrip-{}", Uuid::new_v4()));
    let (mut backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 1);
    let BossResult::Summoned { session_id, .. } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "selection",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("expected queued employee")
    };
    let stale = backend
        .task_state
        .lock()
        .sessions
        .iter()
        .find(|session| session.id == session_id)
        .unwrap()
        .clone();
    let target = crate::model_catalog::cached_models(ProviderKind::Claude)
        .unwrap_or_else(|| crate::model_catalog::fallback_models(ProviderKind::Claude))
        .into_iter()
        .find(|model| !model.reasoning_efforts.is_empty())
        .unwrap();
    let effort = target.reasoning_efforts.last().unwrap().id.clone();
    set_model_policy(&backend, ProviderKind::Claude, &target.id, 0, 1);
    // Keep local launch preparation real, replacing only the provider process.
    backend.set_daemon_address("http://127.0.0.1:1".into());
    backend.runtime_test_cli = Some("/usr/bin/true".into());
    let mut settings = backend.settings.get();
    settings
        .provider_binary_overrides
        .insert(ProviderKind::Claude, stub_binary(&root, "claude-stub"));
    backend.settings.replace(settings).unwrap();
    let capture = Arc::new(CaptureDriver::default());
    let launched = Arc::new(Mutex::new(Vec::new()));
    let observed = launched.clone();
    let driver = capture.clone();
    backend.runtime_test_start = Some(Arc::new(move |provider, options, _| {
        observed
            .lock()
            .push((provider, options.model, options.reasoning_effort));
        Ok(DriverHandle::from_control(driver.clone()))
    }));
    let backend = Arc::new(backend);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let shutdown = Arc::new(AtomicBool::new(false));
    let server_backend = backend.clone();
    let server_shutdown = shutdown.clone();
    let server = std::thread::spawn(move || {
        crate::serve(
            listener,
            "selection-test".into(),
            server_backend,
            server_shutdown,
            ServerOptions {
                allow_shutdown: true,
                ..Default::default()
            },
        )
        .unwrap()
    });
    let writer = DaemonClient::connect(&address, "selection-test".into()).unwrap();
    let reader = DaemonClient::connect(&address, "selection-test".into()).unwrap();
    let broadcasts = reader.subscribe_task_state();
    // A barrier request ensures both clients are registered before mutation.
    reader
        .request(Uuid::nil(), Uuid::nil(), Command::LoadTaskState)
        .unwrap();
    let request = |command| writer.request(Uuid::nil(), Uuid::nil(), command).unwrap();
    request(Command::Boss {
        operation: BossOperation::Control {
            session_id,
            action: EmployeeControl::SetModel {
                provider: ProviderKind::Claude,
                model: target.id.clone(),
                reasoning_effort: Some(effort.clone()),
            },
        },
    });
    broadcasts.recv_timeout(Duration::from_secs(5)).unwrap();
    let assert_selection = |session: &AgentSession| {
        assert_eq!(session.provider, ProviderKind::Claude);
        assert_eq!(session.model.as_deref(), Some(target.id.as_str()));
        assert_eq!(session.reasoning_effort.as_deref(), Some(effort.as_str()));
    };
    let catalog = |client: &DaemonClient| {
        let ResponsePayload::TaskState { sessions, .. } = client
            .request(Uuid::nil(), Uuid::nil(), Command::LoadTaskState)
            .unwrap()
        else {
            panic!("expected catalog")
        };
        sessions
            .into_iter()
            .find(|session| session.id == session_id)
            .unwrap()
    };
    let detail = |client: &DaemonClient| {
        let ResponsePayload::Session {
            session: Some(session),
        } = client
            .request(
                Uuid::nil(),
                Uuid::nil(),
                Command::HydrateSession { session_id },
            )
            .unwrap()
        else {
            panic!("expected hydrated employee")
        };
        assert!(session.detail_loaded);
        session
    };
    // A client clock ahead of the daemon reproduces the timestamp overwrite.
    // Full, list-only and incremental saves all cross the generic RPC fence.
    for (index, (skeleton, incremental)) in [(false, false), (true, false), (false, true)]
        .into_iter()
        .enumerate()
    {
        let mut incoming = if skeleton {
            stale.list_projection()
        } else {
            stale.clone()
        };
        incoming.updated_at += (index as u64 + 1) * 10_000;
        // The title edit is current, while launch selection stays stale.
        incoming.metadata_revision = catalog(&writer).metadata_revision;
        incoming.title = format!("Stale client metadata edit {index}");
        let mut tails = Vec::new();
        if incremental {
            tails.push(SessionDetailTail {
                session_id,
                messages_from: 0,
                transcript_blocks_from: 0,
                prefix_signature: crate::model::detail_prefix_signature(&[], &[]),
            });
        }
        let ResponsePayload::TaskStateSaved { sessions } = request(Command::SaveTaskState {
            projects: Vec::new(),
            live_session_ids: Vec::new(),
            sessions: vec![incoming],
            session_tails: tails,
        }) else {
            panic!("expected save acknowledgement")
        };
        assert_selection(&sessions[0]);
        broadcasts.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_selection(&catalog(&reader));
        assert_selection(&detail(&reader));
    }
    assert_eq!(
        backend.boss.employee(session_id).unwrap().lifecycle(),
        EmployeeLifecycle::Queued
    );
    // Open capacity and dispatch with a controlled provider runtime. The
    // production dispatcher copies the ticket, sends its prompt, and persists.
    set_model_policy(&backend, ProviderKind::Claude, &target.id, 1, 1);
    backend
        .dispatch_queued_head(&backend.boss.employee(session_id).unwrap())
        .unwrap();
    assert_eq!(
        backend.boss.employee(session_id).unwrap().lifecycle(),
        EmployeeLifecycle::Working
    );
    assert_eq!(capture.prompts.lock().len(), 1);
    assert_eq!(
        *launched.lock(),
        vec![(
            ProviderKind::Claude,
            Some(target.id.clone()),
            Some(effort.clone())
        )]
    );
    assert_selection(&detail(&reader));
    // Now the transcript is hydrated: its stale full save still cannot change
    // selection or erase the daemon's prompt while it is working.
    let mut incoming = stale.clone();
    incoming.updated_at += 40_000;
    incoming.metadata_revision = catalog(&writer).metadata_revision;
    incoming.title = "Stale working client metadata edit".into();
    incoming.reasoning_effort = None;
    request(Command::SaveTaskState {
        projects: Vec::new(),
        live_session_ids: Vec::new(),
        sessions: vec![incoming],
        session_tails: Vec::new(),
    });
    broadcasts.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_selection(&catalog(&reader));
    let hydrated = detail(&reader);
    assert_selection(&hydrated);
    assert!(!hydrated.messages.is_empty());
    let mut reloaded = backend.task_store.load().unwrap();
    let stored = reloaded
        .sessions
        .iter_mut()
        .find(|session| session.id == session_id)
        .unwrap();
    assert!(!stored.detail_loaded);
    assert_selection(stored);
    backend.task_store.hydrate(stored).unwrap();
    assert_selection(stored);
    assert!(!stored.messages.is_empty());
    // A newly connected client sees the same selection without old UI state.
    let reconnected = DaemonClient::connect(&address, "selection-test".into()).unwrap();
    assert_selection(&catalog(&reconnected));
    assert_selection(&detail(&reconnected));
    // Human Boss-chat picker saves remain authoritative on this managed path.
    let mut chat = backend
        .task_state
        .lock()
        .sessions
        .iter()
        .find(|session| session.id == boss)
        .unwrap()
        .clone();
    chat.provider = ProviderKind::Claude;
    chat.model = Some(target.id.clone());
    chat.reasoning_effort = Some(effort.clone());
    chat.updated_at += 30_000;
    let ResponsePayload::TaskStateSaved { sessions } = request(Command::SaveTaskState {
        projects: Vec::new(),
        live_session_ids: Vec::new(),
        sessions: vec![chat],
        session_tails: Vec::new(),
    }) else {
        panic!("expected Boss chat save")
    };
    assert_selection(&sessions[0]);
    broadcasts.recv_timeout(Duration::from_secs(5)).unwrap();
    for _ in broadcasts.try_iter() {}
    let mut chat = sessions[0].clone();
    chat.reasoning_effort = None;
    chat.updated_at += 1;
    request(Command::SaveTaskState {
        projects: Vec::new(),
        live_session_ids: Vec::new(),
        sessions: vec![chat],
        session_tails: Vec::new(),
    });
    // Effort alone is a catalog change, even without a model/title edit.
    broadcasts.recv_timeout(Duration::from_secs(5)).unwrap();
    let ResponsePayload::TaskState { sessions, .. } = reader
        .request(Uuid::nil(), Uuid::nil(), Command::LoadTaskState)
        .unwrap()
    else {
        panic!("expected catalog")
    };
    assert_eq!(
        sessions
            .iter()
            .find(|session| session.id == boss)
            .unwrap()
            .reasoning_effort,
        None
    );
    reader.force_disconnect();
    reconnected.force_disconnect();
    writer.shutdown();
    server.join().unwrap();
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// `setModel` on a working employee is one atomic reconfigure: the open
/// turn closes as an intentional interruption — never a failure — the
/// ticket re-enters admission on the new pair carrying a "verify and
/// continue" prompt, and the superseded runtime retires. The
/// destination pool stays saturated here so the reticket is observably
/// queued rather than dispatched.
#[test]
fn setmodel_on_a_working_employee_interrupts_and_requeues() {
    use waku_protocol::boss::{BossOperation, BossResult, EmployeeControl, EmployeeLifecycle};
    use waku_protocol::model::TurnInterruption;
    use waku_protocol::resources::{AdmissionClaim, ResourceSet};
    let root = std::env::temp_dir().join(format!("summon-setmodel-live-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    // The catalog is host-cached in tests too — pick a destination
    // model that exists wherever the suite runs.
    let other_model = crate::model_catalog::cached_models(ProviderKind::Codex)
        .unwrap_or_else(|| crate::model_catalog::fallback_models(ProviderKind::Codex))
        .into_iter()
        .find(|model| model.id != "gpt-5.5")
        .expect("the codex catalog has a second model")
        .id;
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 2);
    let _held = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");

    let BossResult::Summoned {
        session_id, state, ..
    } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "rekey",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);
    // Grant by hand and walk the ticket to `working` the way the
    // dispatch fixture does — no provider binary exists in tests.
    let reservation = Uuid::from_u128(session_id.as_u128() ^ 1);
    let attempt = backend
        .resource_broker()
        .unwrap()
        .try_admission(
            session_id,
            reservation,
            ResourceSet::default(),
            "summon dispatch".into(),
            AdmissionClaim {
                daemon: backend.boss.document().identity.id,
                provider: ProviderKind::Codex.id().into(),
                model: "gpt-5.5".into(),
                live_limit: 1,
                hard_cap: 2,
                allow_burst: true,
                skip_wait_order: false,
            },
        )
        .unwrap();
    assert!(attempt.granted);
    assert!(
        backend
            .boss
            .mark_dispatching(session_id, 1, Some(reservation), false)
            .unwrap()
    );
    assert!(backend.boss.mark_working(session_id, 1).unwrap());
    // The runtime is live with a turn in flight.
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == session_id)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        session.begin_turn("Work on rekey");
        backend.task_store.save(&mut state).unwrap();
    }
    backend
        .agent
        .note_driver_event(session_id, &DriverEvent::TurnStarted);
    let capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        session_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(capture.clone()),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.to_path_buf(),
        },
    );

    // A different provider+model pair is a different capacity claim —
    // saturate it so the reticket waits observably instead of dispatching.
    set_model_policy(&backend, ProviderKind::Codex, &other_model, 1, 1);
    hold_model_slot(&backend, ProviderKind::Codex, &other_model);
    backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id,
                action: EmployeeControl::SetModel {
                    provider: ProviderKind::Codex,
                    model: other_model.clone(),
                    reasoning_effort: Some("high".into()),
                },
            },
            &EventSink::detached(),
        )
        .unwrap();

    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Queued);
    let ticket = employee.ticket.as_ref().unwrap();
    assert_eq!(ticket.provider, ProviderKind::Codex);
    assert_eq!(ticket.model, other_model);
    assert_eq!(ticket.reasoning_effort.as_deref(), Some("high"));
    assert!(
        ticket
            .pending_prompts
            .iter()
            .any(|prompt| prompt.contains(&other_model) && prompt.contains("Verify the state")),
        "the reconfigure parks a continuation prompt: {:?}",
        ticket.pending_prompts
    );
    // The superseded runtime is gone; the cut turn reads interrupted by
    // the daemon, never failed, and the record stays uncancelled.
    assert!(!backend.sessions.lock().contains_key(&session_id));
    assert_eq!(*capture.shutdowns.lock(), 1);
    assert!(!employee.cancelled);
    assert!(!backend.agent.has_open_turn(session_id));
    let state = backend.task_state.lock();
    let session = state
        .sessions
        .iter()
        .find(|session| session.id == session_id)
        .unwrap();
    let turn = session.turns.last().unwrap();
    assert_eq!(turn.status, TurnStatus::Interrupted);
    assert_eq!(turn.interruption, Some(TurnInterruption::Daemon));
    assert_ne!(session.status, SessionStatus::Failed);
    drop(state);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// A same-pair `setModel` — effort-only — retunes the live runtime in
/// place: the driver takes the options, the open turn is cancelled so
/// the retune applies at the next turn boundary, and a continuation
/// prompt parks behind the settle to resume the assignment.
#[test]
fn setmodel_retunes_a_working_employees_runtime_in_place() {
    use waku_protocol::boss::{BossOperation, BossResult, EmployeeControl, EmployeeLifecycle};
    use waku_protocol::resources::{AdmissionClaim, ResourceSet};
    let root = std::env::temp_dir().join(format!("summon-setmodel-place-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    let (model, effort) = catalog_model_and_non_default_effort(ProviderKind::Codex);
    set_model_policy(&backend, ProviderKind::Codex, &model, 1, 2);
    let _held = hold_model_slot(&backend, ProviderKind::Codex, &model);

    let BossResult::Summoned { session_id, .. } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(&backend, &root, "retune", ProviderKind::Codex, Some(&model)),
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    let reservation = Uuid::from_u128(session_id.as_u128() ^ 1);
    let attempt = backend
        .resource_broker()
        .unwrap()
        .try_admission(
            session_id,
            reservation,
            ResourceSet::default(),
            "summon dispatch".into(),
            AdmissionClaim {
                daemon: backend.boss.document().identity.id,
                provider: ProviderKind::Codex.id().into(),
                model: model.clone(),
                live_limit: 1,
                hard_cap: 2,
                allow_burst: true,
                skip_wait_order: false,
            },
        )
        .unwrap();
    assert!(attempt.granted);
    assert!(
        backend
            .boss
            .mark_dispatching(session_id, 1, Some(reservation), false)
            .unwrap()
    );
    assert!(backend.boss.mark_working(session_id, 1).unwrap());
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == session_id)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        session.begin_turn("Work on retune");
        backend.task_store.save(&mut state).unwrap();
    }
    backend
        .agent
        .note_driver_event(session_id, &DriverEvent::TurnStarted);
    let capture = Arc::new(CaptureDriver {
        applies_options: true,
        ..Default::default()
    });
    backend.sessions.lock().insert(
        session_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(capture.clone()),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.to_path_buf(),
        },
    );

    backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id,
                action: EmployeeControl::SetModel {
                    provider: ProviderKind::Codex,
                    model: model.clone(),
                    reasoning_effort: Some(effort.clone()),
                },
            },
            &EventSink::detached(),
        )
        .unwrap();

    // The runtime kept its slot — options and a cancel landed, no
    // shutdown — and the continuation waits behind the settle.
    assert_eq!(*capture.shutdowns.lock(), 0);
    assert_eq!(*capture.cancels.lock(), 1);
    {
        let options = capture.options.lock();
        assert_eq!(options.len(), 1);
        assert_eq!(options[0].model.as_deref(), Some(model.as_str()));
        assert_eq!(
            options[0].reasoning_effort.as_deref(),
            Some(effort.as_str())
        );
    }
    assert!(backend.agent.has_queued(session_id));
    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Working);
    assert_eq!(
        employee
            .ticket
            .as_ref()
            .and_then(|ticket| ticket.reasoning_effort.as_deref()),
        Some(effort.as_str()),
        "a later resume replays the ticket — its stored effort moves too"
    );
    let state = backend.task_state.lock();
    let session = state
        .sessions
        .iter()
        .find(|session| session.id == session_id)
        .unwrap();
    assert_eq!(session.reasoning_effort.as_deref(), Some(effort.as_str()));
    drop(state);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// `setModel` rejects what the catalog cannot serve — an unlisted model
/// and an effort the model does not support — before touching anything.
#[test]
fn setmodel_dispatch_uses_the_current_ticket_after_a_script_switch() {
    use waku_protocol::boss::{BossOperation, BossResult, EmployeeLifecycle};
    let root = std::env::temp_dir().join(format!("stale-model-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 1);
    let BossResult::Summoned { session_id, .. } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "queued switch",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("expected summon")
    };
    // Scheduler has copied the old queued head; switch commits before it
    // acquires the lifecycle lock. Both pools remain closed for the switch.
    let stale = backend.boss.employee(session_id).unwrap();
    set_model_policy(&backend, ProviderKind::Claude, "claude-opus-4-5", 0, 1);
    backend.handle_boss_operation(Some(boss), BossOperation::Eval {
        script: format!("control(\"{session_id}\", #{{type: \"setModel\", provider: \"claude\", model: \"claude-opus-4-5\"}})"),
    }, &EventSink::detached()).unwrap();
    // Old pool has capacity now; it must not admit or launch the old head.
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    assert!(!backend.dispatch_queued_head(&stale).unwrap());
    let current = backend.boss.employee(session_id).unwrap();
    assert_eq!(current.lifecycle(), EmployeeLifecycle::Queued);
    assert_eq!(
        current.ticket.as_ref().unwrap().provider,
        ProviderKind::Claude
    );
    assert!(!backend.sessions.lock().contains_key(&session_id));
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn setmodel_recovers_an_expired_employee_atomically() {
    use waku_protocol::boss::{BossOperation, EmployeeControl, EmployeeLifecycle};
    let (initial_codex_model, _) = catalog_model_and_non_default_effort(ProviderKind::Codex);
    for provider in [ProviderKind::Codex, ProviderKind::Claude] {
        let root = std::env::temp_dir().join(format!("expired-model-{}", Uuid::new_v4()));
        let (backend, boss) = summon_test_backend(&root);
        set_model_policy(&backend, ProviderKind::Codex, &initial_codex_model, 1, 1);
        backend
            .handle_boss_operation(
                Some(boss),
                summon_op(
                    &backend,
                    &root,
                    "recover",
                    ProviderKind::Codex,
                    Some(&initial_codex_model),
                ),
                &EventSink::detached(),
            )
            .unwrap_err();
        let session_id = backend
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|session| session.id != boss)
            .unwrap()
            .id;
        {
            let mut state = backend.task_state.lock();
            let session = state
                .sessions
                .iter_mut()
                .find(|s| s.id == session_id)
                .unwrap();
            backend.task_store.hydrate(session).unwrap();
            session.begin_turn("preserve this assignment");
            session.provider_cursor = Some(ProviderResumeCursor::Codex {
                thread_id: "old-thread".into(),
            });
            backend.task_store.save(&mut state).unwrap();
        }
        let before = backend.boss.employee(session_id).unwrap();
        assert!(before.expired());
        let control = |model: &str, effort: Option<String>| {
            backend.handle_boss_operation(
                Some(boss),
                BossOperation::Control {
                    session_id,
                    action: EmployeeControl::SetModel {
                        provider,
                        model: model.into(),
                        reasoning_effort: effort,
                    },
                },
                &EventSink::detached(),
            )
        };
        assert!(control("no-such-model", None).is_err());
        let (model, valid_effort) = catalog_model_and_non_default_effort(provider);
        assert!(control(&model, Some("light-speed".into())).is_err());
        let unchanged = backend.boss.employee(session_id).unwrap();
        assert!(unchanged.expired());
        assert_eq!(
            unchanged.ticket.as_ref().unwrap().generation,
            before.ticket.as_ref().unwrap().generation
        );
        assert!(!backend.sessions.lock().contains_key(&session_id));
        set_model_policy(&backend, provider, &model, 0, 1);
        let requested_effort = (provider == ProviderKind::Codex).then(|| valid_effort.clone());
        let (_, effort) = backend
            .validate_employee_model(provider, &model, requested_effort)
            .unwrap();
        if provider == ProviderKind::Claude {
            backend.handle_boss_operation(Some(boss), BossOperation::Eval {
                script: format!("control(\"{session_id}\", #{{type: \"setModel\", provider: \"claude\", model: \"{model}\"}})"),
            }, &EventSink::detached()).unwrap();
        } else {
            control(&model, effort.clone()).unwrap();
        }
        let employee = backend.boss.employee(session_id).unwrap();
        assert_eq!(employee.lifecycle(), EmployeeLifecycle::Queued);
        let ticket = employee.ticket.as_ref().unwrap();
        assert_eq!(ticket.provider, provider);
        assert_eq!(ticket.model, model);
        assert_eq!(ticket.reasoning_effort, effort);
        assert_eq!(
            ticket.generation,
            before.ticket.as_ref().unwrap().generation + 1
        );
        assert_eq!(ticket.resume_count, 1);
        assert!(ticket.prompt.is_empty());
        assert_eq!(ticket.pending_prompts.len(), 1);
        assert!(!ticket.blocked_by.is_empty());
        assert!(!backend.sessions.lock().contains_key(&session_id));
        let capture = Arc::new(CaptureDriver::default());
        set_model_policy(&backend, provider, &model, 1, 1);
        backend.sessions.lock().insert(
            session_id,
            RuntimeEntry {
                mode: Default::default(),
                _admission: None,
                plan_gate: None,
                runtime_id: Uuid::new_v4(),
                driver: DriverHandle::from_control(capture.clone()),
                stable: None,
                last_active: std::time::Instant::now(),
                resumable: true,
                computer_use_available: false,
                provider,
                cwd: root.clone(),
            },
        );
        // A stale scheduler snapshot is harmless after the first dispatch.
        assert!(backend.dispatch_queued_head(&employee).unwrap());
        assert!(!backend.dispatch_queued_head(&employee).unwrap());
        assert_eq!(capture.prompts.lock().len(), 1);
        assert!(capture.prompts.lock()[0].contains("Verify the state"));
        let state = backend.task_state.lock();
        let session = state.sessions.iter().find(|s| s.id == session_id).unwrap();
        assert_eq!(session.provider, provider);
        assert_eq!(session.model.as_deref(), Some(model.as_str()));
        assert_eq!(session.reasoning_effort, effort);
        assert!(
            session
                .messages
                .iter()
                .any(|m| m.content.contains("preserve this assignment"))
        );
        if provider == ProviderKind::Codex {
            assert!(matches!(
                session.provider_cursor,
                Some(ProviderResumeCursor::Codex { .. })
            ));
        } else {
            assert!(session.provider_cursor.is_none());
            assert!(
                session
                    .suspended_provider_sessions
                    .iter()
                    .any(|s| s.provider == ProviderKind::Codex)
            );
        }
        drop(state);
        drop(backend);
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn setmodel_validates_the_selection_before_reconfiguring() {
    use waku_protocol::boss::{BossOperation, BossResult, EmployeeControl, EmployeeLifecycle};
    let root = std::env::temp_dir().join(format!("summon-setmodel-bad-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    let _held = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");
    let BossResult::Summoned { session_id, .. } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "validate",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    let control = |provider, model: &str, effort: Option<&str>| {
        backend.handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id,
                action: EmployeeControl::SetModel {
                    provider,
                    model: model.to_owned(),
                    reasoning_effort: effort.map(str::to_owned),
                },
            },
            &EventSink::detached(),
        )
    };
    assert!(
        format!(
            "{:#}",
            control(ProviderKind::Codex, "no-such-model", None).unwrap_err()
        )
        .contains("is not listed")
    );
    assert!(
        format!(
            "{:#}",
            control(
                ProviderKind::Codex,
                &crate::model_catalog::cached_models(ProviderKind::Codex)
                    .unwrap_or_else(|| {
                        crate::model_catalog::fallback_models(ProviderKind::Codex)
                    })
                    .first()
                    .expect("the codex catalog has models")
                    .id
                    .clone(),
                Some("light-speed"),
            )
            .unwrap_err()
        )
        .contains("reasoning effort is not supported")
    );
    // Neither miss touched the queued ticket.
    let ticket = backend.boss.employee(session_id).unwrap().ticket.unwrap();
    assert_eq!(ticket.model, "gpt-5.5");
    assert_eq!(
        backend.boss.employee(session_id).unwrap().lifecycle(),
        EmployeeLifecycle::Queued
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// The requeue half of `setModel` on a working employee relaunches on the
/// NEW pair: dispatch syncs the ticket's provider/model/effort into the
/// session before the runtime starts, suspends the old provider's resume
/// cursor instead of handing the target a foreign one (which fails the
/// launch), and leaves a transcript-read note for the fresh thread.
#[test]
fn setmodel_requeue_relaunches_on_the_new_provider() {
    use waku_protocol::boss::{BossOperation, BossResult, EmployeeControl, EmployeeLifecycle};
    use waku_protocol::model::{TranscriptNotice, TurnInterruption};
    use waku_protocol::resources::{AdmissionClaim, ResourceSet};
    let root = std::env::temp_dir().join(format!("summon-setmodel-relaunch-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 2);
    let _held = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");
    let BossResult::Summoned { session_id, .. } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "rekey",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    // Walk the ticket to working by hand — no provider binary exists in
    // tests — with a live runtime, a turn in flight, and a resumable
    // Codex thread on the session.
    let reservation = Uuid::from_u128(session_id.as_u128() ^ 1);
    let attempt = backend
        .resource_broker()
        .unwrap()
        .try_admission(
            session_id,
            reservation,
            ResourceSet::default(),
            "summon dispatch".into(),
            AdmissionClaim {
                daemon: backend.boss.document().identity.id,
                provider: ProviderKind::Codex.id().into(),
                model: "gpt-5.5".into(),
                live_limit: 1,
                hard_cap: 2,
                allow_burst: true,
                skip_wait_order: false,
            },
        )
        .unwrap();
    assert!(attempt.granted);
    assert!(
        backend
            .boss
            .mark_dispatching(session_id, 1, Some(reservation), false)
            .unwrap()
    );
    assert!(backend.boss.mark_working(session_id, 1).unwrap());
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == session_id)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        session.begin_turn("Work on rekey");
        session.provider_cursor = Some(ProviderResumeCursor::Codex {
            thread_id: "thread-1".into(),
        });
        backend.task_store.save(&mut state).unwrap();
    }
    backend
        .agent
        .note_driver_event(session_id, &DriverEvent::TurnStarted);
    backend.sessions.lock().insert(
        session_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(Arc::new(CaptureDriver::default())),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: true,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.to_path_buf(),
        },
    );

    // Reconfigure to Claude with its pool held closed — the reticket stays
    // observably queued until the test opens capacity.
    set_model_policy(&backend, ProviderKind::Claude, "claude-opus-4-5", 0, 1);
    backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id,
                action: EmployeeControl::SetModel {
                    provider: ProviderKind::Claude,
                    model: "claude-opus-4-5".into(),
                    reasoning_effort: None,
                },
            },
            &EventSink::detached(),
        )
        .unwrap();
    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Queued);
    assert!(!backend.sessions.lock().contains_key(&session_id));
    let state = backend.task_state.lock();
    let session = state
        .sessions
        .iter()
        .find(|session| session.id == session_id)
        .unwrap();
    let turn = session.turns.last().unwrap();
    assert_eq!(turn.interruption, Some(TurnInterruption::Daemon));
    drop(state);

    // Capacity frees; the re-admitted dispatch relaunches. The capture
    // runtime stands in for the freshly spawned driver.
    set_model_policy(&backend, ProviderKind::Claude, "claude-opus-4-5", 1, 1);
    let capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        session_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(capture.clone()),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: true,
            computer_use_available: false,
            provider: ProviderKind::Claude,
            cwd: root.to_path_buf(),
        },
    );
    backend
        .dispatch_queued_head(&backend.boss.employee(session_id).unwrap())
        .unwrap();

    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Working);
    let state = backend.task_state.lock();
    let session = state
        .sessions
        .iter()
        .find(|session| session.id == session_id)
        .unwrap();
    assert_eq!(session.provider, ProviderKind::Claude);
    assert_eq!(session.model.as_deref(), Some("claude-opus-4-5"));
    // The Codex thread suspended rather than feeding a foreign cursor to
    // the Claude launch.
    assert!(session.provider_cursor.is_none());
    assert!(
        session
            .suspended_provider_sessions
            .iter()
            .any(|entry| entry.provider == ProviderKind::Codex)
    );
    assert!(session.messages.iter().any(|message| {
        matches!(
            message.notice,
            Some(TranscriptNotice::ProviderSwitched {
                from: ProviderKind::Codex,
                to: ProviderKind::Claude,
                ..
            })
        )
    }));
    drop(state);
    let prompts = capture.prompts.lock();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("Work on rekey"), "{}", prompts[0]);
    assert!(prompts[0].contains("Verify the state"), "{}", prompts[0]);
    assert!(
        prompts[0].contains("goddard-agent read"),
        "the handoff points the fresh thread at the transcript: {}",
        prompts[0]
    );
    drop(prompts);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// A same-provider `setModel` also re-enters admission — but only the
/// model changed, so the provider's own resume cursor survives and the
/// relaunch continues the same thread on the new model.
#[test]
fn setmodel_requeue_keeps_the_same_providers_cursor() {
    use waku_protocol::boss::{BossOperation, BossResult, EmployeeControl, EmployeeLifecycle};
    use waku_protocol::model::TranscriptNotice;
    use waku_protocol::resources::{AdmissionClaim, ResourceSet};
    let root = std::env::temp_dir().join(format!("summon-setmodel-samepair-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    let other_model = crate::model_catalog::cached_models(ProviderKind::Codex)
        .unwrap_or_else(|| crate::model_catalog::fallback_models(ProviderKind::Codex))
        .into_iter()
        .find(|model| model.id != "gpt-5.5")
        .expect("the codex catalog has a second model")
        .id;
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 2);
    let _held = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");
    let BossResult::Summoned { session_id, .. } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "retune",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    let reservation = Uuid::from_u128(session_id.as_u128() ^ 1);
    let attempt = backend
        .resource_broker()
        .unwrap()
        .try_admission(
            session_id,
            reservation,
            ResourceSet::default(),
            "summon dispatch".into(),
            AdmissionClaim {
                daemon: backend.boss.document().identity.id,
                provider: ProviderKind::Codex.id().into(),
                model: "gpt-5.5".into(),
                live_limit: 1,
                hard_cap: 2,
                allow_burst: true,
                skip_wait_order: false,
            },
        )
        .unwrap();
    assert!(attempt.granted);
    assert!(
        backend
            .boss
            .mark_dispatching(session_id, 1, Some(reservation), false)
            .unwrap()
    );
    assert!(backend.boss.mark_working(session_id, 1).unwrap());
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == session_id)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        session.begin_turn("Work on retune");
        session.provider_cursor = Some(ProviderResumeCursor::Codex {
            thread_id: "thread-1".into(),
        });
        backend.task_store.save(&mut state).unwrap();
    }
    backend
        .agent
        .note_driver_event(session_id, &DriverEvent::TurnStarted);
    // A model change is a different capacity claim even within one
    // provider — it routes through admission, never the in-session retune.
    backend.sessions.lock().insert(
        session_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(Arc::new(CaptureDriver::default())),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: true,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.to_path_buf(),
        },
    );

    set_model_policy(&backend, ProviderKind::Codex, &other_model, 0, 1);
    backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id,
                action: EmployeeControl::SetModel {
                    provider: ProviderKind::Codex,
                    model: other_model.clone(),
                    reasoning_effort: None,
                },
            },
            &EventSink::detached(),
        )
        .unwrap();
    assert_eq!(
        backend.boss.employee(session_id).unwrap().lifecycle(),
        EmployeeLifecycle::Queued
    );

    set_model_policy(&backend, ProviderKind::Codex, &other_model, 1, 1);
    let capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        session_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(capture.clone()),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: true,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.to_path_buf(),
        },
    );
    backend
        .dispatch_queued_head(&backend.boss.employee(session_id).unwrap())
        .unwrap();

    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Working);
    let state = backend.task_state.lock();
    let session = state
        .sessions
        .iter()
        .find(|session| session.id == session_id)
        .unwrap();
    assert_eq!(session.provider, ProviderKind::Codex);
    assert_eq!(session.model.as_deref(), Some(other_model.as_str()));
    // Same provider — the Codex thread resumes on the new model.
    assert!(
        matches!(
            session.provider_cursor,
            Some(ProviderResumeCursor::Codex { .. })
        ),
        "the same-provider cursor must survive: {:?}",
        session.provider_cursor
    );
    assert!(session.suspended_provider_sessions.is_empty());
    assert!(session.messages.iter().any(|message| {
        matches!(
            message.notice,
            Some(TranscriptNotice::Status {
                kind: crate::model::TranscriptNoticeStatus::ModelSwitched,
            })
        )
    }));
    drop(state);
    assert!(capture.prompts.lock()[0].contains("Verify the state"));
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// `setModel` with no named effort still lands a concrete rung: a packed
/// model id (`<base>-<effort>`) carries its own, a bare id falls to the
/// catalog's declared default — provider turns only omit `effort` when the
/// selection carries none, which is how a switched employee kept running
/// its old reasoning level. A model with no ladder keeps the provider
/// default.
#[test]
fn setmodel_resolves_the_selections_effective_effort() {
    use waku_protocol::boss::{BossOperation, BossResult, EmployeeControl, EmployeeLifecycle};
    let root = std::env::temp_dir().join(format!("summon-setmodel-effort-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    let catalog = |provider| {
        crate::model_catalog::cached_models(provider)
            .unwrap_or_else(|| crate::model_catalog::fallback_models(provider))
    };
    let codex_ladder = catalog(ProviderKind::Codex)
        .into_iter()
        .find(|model| !model.reasoning_efforts.is_empty())
        .expect("the codex catalog names a model with an effort ladder");
    set_model_policy(&backend, ProviderKind::Codex, &codex_ladder.id, 1, 1);
    let _held = hold_model_slot(&backend, ProviderKind::Codex, &codex_ladder.id);
    let BossResult::Summoned { session_id, .. } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "effort",
                ProviderKind::Codex,
                Some(&codex_ladder.id),
            ),
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    let control = |provider, model: &str, effort: Option<&str>| {
        backend
            .handle_boss_operation(
                Some(boss),
                BossOperation::Control {
                    session_id,
                    action: EmployeeControl::SetModel {
                        provider,
                        model: model.to_owned(),
                        reasoning_effort: effort.map(str::to_owned),
                    },
                },
                &EventSink::detached(),
            )
            .unwrap();
        let employee = backend.boss.employee(session_id).unwrap();
        assert_eq!(employee.lifecycle(), EmployeeLifecycle::Queued);
        employee.ticket.clone().expect("a queued ticket")
    };

    // Cross-provider without a named effort: the ticket lands on the
    // target model's declared default, never the rung being left behind.
    let claude_ladder = catalog(ProviderKind::Claude)
        .into_iter()
        .find(|model| model.default_reasoning_effort.is_some())
        .expect("the claude catalog names a model with a default effort");
    set_model_policy(&backend, ProviderKind::Claude, &claude_ladder.id, 1, 1);
    let _held_claude = hold_model_slot(&backend, ProviderKind::Claude, &claude_ladder.id);
    let ticket = control(ProviderKind::Claude, &claude_ladder.id, None);
    assert_eq!(ticket.provider, ProviderKind::Claude);
    assert_eq!(ticket.model, claude_ladder.id);
    assert_eq!(
        ticket.reasoning_effort.as_deref(),
        claude_ladder.default_reasoning_effort.as_deref(),
        "an unnamed effort resolves to the target model's catalog default"
    );

    // A packed alias carries its own rung and stores the base id.
    let rung = codex_ladder
        .reasoning_efforts
        .iter()
        .map(|option| option.id.clone())
        .find(|id| Some(id) != codex_ladder.default_reasoning_effort.as_ref())
        .or_else(|| codex_ladder.reasoning_efforts.first().map(|o| o.id.clone()))
        .expect("the ladder names a rung");
    let packed = format!("{}-{rung}", codex_ladder.id);
    let ticket = control(ProviderKind::Codex, &packed, None);
    assert_eq!(
        ticket.model, codex_ladder.id,
        "the packed id stores its base"
    );
    assert_eq!(
        ticket.reasoning_effort.as_deref(),
        Some(rung.as_str()),
        "the packed id's effort suffix is not dropped"
    );

    // An explicit pin still wins, and a model without a ladder keeps the
    // provider default rather than inventing a rung.
    let ticket = control(ProviderKind::Codex, &codex_ladder.id, Some(&rung));
    assert_eq!(ticket.reasoning_effort.as_deref(), Some(rung.as_str()));
    if let Some(bare) = catalog(ProviderKind::Claude)
        .into_iter()
        .find(|model| model.reasoning_efforts.is_empty())
    {
        set_model_policy(&backend, ProviderKind::Claude, &bare.id, 1, 1);
        let _held_bare = hold_model_slot(&backend, ProviderKind::Claude, &bare.id);
        let ticket = control(ProviderKind::Claude, &bare.id, None);
        assert_eq!(
            ticket.reasoning_effort, None,
            "a model with no ladder keeps the provider default"
        );
    }
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// A same-pair `setModel` with no named effort retunes the live runtime
/// to the model's catalog default — the stale rung the thread kept before
/// is exactly the one an omitted `effort` would have preserved.
#[test]
fn setmodel_retune_resets_to_the_models_default_effort() {
    use waku_protocol::boss::{BossOperation, BossResult, EmployeeControl, EmployeeLifecycle};
    use waku_protocol::resources::{AdmissionClaim, ResourceSet};
    let root = std::env::temp_dir().join(format!("summon-setmodel-reset-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    let catalog = crate::model_catalog::cached_models(ProviderKind::Codex)
        .unwrap_or_else(|| crate::model_catalog::fallback_models(ProviderKind::Codex));
    let model = catalog
        .iter()
        .find(|model| model.default_reasoning_effort.is_some())
        .expect("the codex catalog names a model with a default effort")
        .clone();
    let default_effort = model.default_reasoning_effort.clone().unwrap();
    let stale = model
        .reasoning_efforts
        .iter()
        .map(|option| option.id.clone())
        .find(|id| id != &default_effort)
        .expect("the ladder names a non-default rung");
    set_model_policy(&backend, ProviderKind::Codex, &model.id, 1, 2);
    let _held = hold_model_slot(&backend, ProviderKind::Codex, &model.id);
    let BossResult::Summoned { session_id, .. } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "reset",
                ProviderKind::Codex,
                Some(&model.id),
            ),
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    let reservation = Uuid::from_u128(session_id.as_u128() ^ 1);
    let attempt = backend
        .resource_broker()
        .unwrap()
        .try_admission(
            session_id,
            reservation,
            ResourceSet::default(),
            "summon dispatch".into(),
            AdmissionClaim {
                daemon: backend.boss.document().identity.id,
                provider: ProviderKind::Codex.id().into(),
                model: model.id.clone(),
                live_limit: 1,
                hard_cap: 2,
                allow_burst: true,
                skip_wait_order: false,
            },
        )
        .unwrap();
    assert!(attempt.granted);
    assert!(
        backend
            .boss
            .mark_dispatching(session_id, 1, Some(reservation), false)
            .unwrap()
    );
    assert!(backend.boss.mark_working(session_id, 1).unwrap());
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == session_id)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        session.begin_turn("Work on reset");
        // The stale rung a resumed provider thread would still hold.
        session.reasoning_effort = Some(stale.clone());
        backend.task_store.save(&mut state).unwrap();
    }
    backend
        .agent
        .note_driver_event(session_id, &DriverEvent::TurnStarted);
    let capture = Arc::new(CaptureDriver {
        applies_options: true,
        ..Default::default()
    });
    backend.sessions.lock().insert(
        session_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(capture.clone()),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.to_path_buf(),
        },
    );

    backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id,
                action: EmployeeControl::SetModel {
                    provider: ProviderKind::Codex,
                    model: model.id.clone(),
                    reasoning_effort: None,
                },
            },
            &EventSink::detached(),
        )
        .unwrap();

    {
        let options = capture.options.lock();
        assert_eq!(options.len(), 1);
        assert_eq!(options[0].model.as_deref(), Some(model.id.as_str()));
        assert_eq!(
            options[0].reasoning_effort.as_deref(),
            Some(default_effort.as_str()),
            "the retune must send a concrete effort, not leave the stale one"
        );
    }
    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Working);
    assert_eq!(
        employee
            .ticket
            .as_ref()
            .and_then(|ticket| ticket.reasoning_effort.as_deref()),
        Some(default_effort.as_str())
    );
    let state = backend.task_state.lock();
    let session = state
        .sessions
        .iter()
        .find(|session| session.id == session_id)
        .unwrap();
    assert_eq!(
        session.reasoning_effort.as_deref(),
        Some(default_effort.as_str())
    );
    drop(state);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// An employee's `prompt` — supervisor resolution or an explicit task —
/// is refused before delivery: the only channels upward are the blocker
/// report and the final report. A non-employee caller without an address
/// gets the retired steer-supervisor error, and a boss prompt to an
/// employee still delivers.
#[test]
fn an_employee_prompt_is_refused_with_the_report_channels() {
    let root = std::env::temp_dir().join(format!("boss-report-channel-{}", Uuid::new_v4()));
    let (backend, supervisor, employee_id, parent_capture, child_capture) =
        employee_finish_fixture(&root);
    let decoy = detach_boss_session(&backend, supervisor);
    let mut settings = backend.settings.get();
    settings.agent_tools_enabled = true;
    backend.settings.replace(settings).unwrap();
    // The command surface refuses before resolving the supervisor target.
    let error = backend
        .handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id: employee_id,
                runtime_id: Uuid::nil(),
                command: Command::AgentPrompt {
                    task_id: None,
                    thread_id: None,
                    provider: None,
                    prompt: "status update".into(),
                    delivery: crate::protocol::AgentPromptDelivery::Interrupt,
                },
            },
            EventSink::detached(),
            Some(employee_id),
        )
        .unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("cannot prompt or steer"), "{text}");
    assert!(text.contains("report-blocker"), "{text}");
    // Supervisor, another task, an unknown id, self, and the empty
    // address — every delivery mode is refused the same way.
    let other = {
        let mut state = backend.task_state.lock();
        let session = AgentSession::new(state.sessions[0].project_id, ProviderKind::Codex);
        let id = session.id;
        state.push_session(session);
        backend.task_store.save(&mut state).unwrap();
        id
    };
    for delivery in [
        crate::protocol::AgentPromptDelivery::Queue,
        crate::protocol::AgentPromptDelivery::Interrupt,
        crate::protocol::AgentPromptDelivery::Steer,
    ] {
        for target in [
            Some(supervisor),
            Some(other),
            Some(Uuid::new_v4()),
            Some(employee_id),
            None,
        ] {
            let error = backend
                .agent_prompt(
                    Some(employee_id),
                    target,
                    None,
                    None,
                    "wrong channel".into(),
                    delivery,
                    EventSink::detached(),
                )
                .unwrap_err();
            assert!(
                error.to_string().contains("cannot prompt or steer"),
                "target {target:?}: {error}"
            );
        }
    }
    // Nothing was delivered anywhere.
    assert!(parent_capture.prompts.lock().is_empty());
    assert!(parent_capture.steers.lock().is_empty());
    assert!(!backend.agent.has_queued(supervisor));
    // A non-employee caller without an address gets the retired
    // steer-supervisor error, not silent supervisor resolution.
    let error = backend
        .agent_prompt(
            Some(decoy),
            None,
            None,
            None,
            "no address".into(),
            crate::protocol::AgentPromptDelivery::Interrupt,
            EventSink::detached(),
        )
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("steer-supervisor is unavailable"),
        "{error}"
    );
    // A boss prompt to a working employee still steers — supervisor
    // controls are untouched by the report-channel restriction.
    backend
        .agent
        .note_driver_event(employee_id, &DriverEvent::TurnStarted);
    backend
        .agent_prompt(
            Some(decoy),
            Some(employee_id),
            None,
            None,
            "direction".into(),
            crate::protocol::AgentPromptDelivery::Interrupt,
            EventSink::detached(),
        )
        .unwrap();
    assert!(
        child_capture
            .steers
            .lock()
            .iter()
            .any(|text| text.contains("direction"))
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// A Boss prompt to a task outside the roster takes the ordinary
/// task-prompt path — the managed-control branch only governs
/// boss-managed targets. Interrupt delivery opens a turn on an idle
/// task and steers into an open one, and the envelope attributes the
/// boss session rather than the human.
#[test]
fn a_boss_prompt_reaches_a_standalone_task() {
    let root = std::env::temp_dir().join(format!("boss-standalone-prompt-{}", Uuid::new_v4()));
    let (backend, supervisor, _employee_id, _parent, _child) = employee_finish_fixture(&root);
    let decoy = detach_boss_session(&backend, supervisor);
    let mut settings = backend.settings.get();
    settings.agent_tools_enabled = true;
    backend.settings.replace(settings).unwrap();
    let project_id = backend.task_state.lock().sessions[0].project_id;
    let standalone = AgentSession::new(project_id, ProviderKind::Codex);
    let standalone_id = standalone.id;
    {
        let mut state = backend.task_state.lock();
        state.push_session(standalone);
        backend.task_store.save(&mut state).unwrap();
    }
    let capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        standalone_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(capture.clone()),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: std::env::temp_dir(),
        },
    );
    // The idle task takes the prompt as a fresh turn — before this
    // reached delivery it bounced as "not a Boss employee".
    backend
        .agent_prompt(
            Some(decoy),
            Some(standalone_id),
            None,
            None,
            "summarize the findings".into(),
            crate::protocol::AgentPromptDelivery::Interrupt,
            EventSink::detached(),
        )
        .unwrap();
    let prompts = capture.prompts.lock().clone();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("summarize the findings"));
    assert!(prompts[0].contains(&decoy.to_string()));
    // An open turn takes the same correction as a steer instead.
    backend
        .agent
        .note_driver_event(standalone_id, &DriverEvent::TurnStarted);
    backend
        .agent_prompt(
            Some(decoy),
            Some(standalone_id),
            None,
            None,
            "narrow the scope".into(),
            crate::protocol::AgentPromptDelivery::Interrupt,
            EventSink::detached(),
        )
        .unwrap();
    assert!(
        capture
            .steers
            .lock()
            .iter()
            .any(|text| text.contains("narrow the scope"))
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// A prompt to a finished employee re-enters admission against
/// current policy — a lowered cap keeps the revival queued rather
/// than resurrecting around the pool.
#[test]
fn an_expired_employees_prompt_requeues_for_admission() {
    use waku_protocol::boss::{BossOperation, EmployeeControl, EmployeeLifecycle};
    let root = std::env::temp_dir().join(format!("summon-revive-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);

    // The first summon grants and fails at launch — expired record.
    let error = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "revive",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("Employee launch failed"));
    let session_id = backend
        .task_state
        .lock()
        .sessions
        .iter()
        .find(|session| session.id != boss)
        .unwrap()
        .id;
    assert!(backend.boss.employee(session_id).unwrap().expired());

    // Close the pool, then prompt the expired employee — it queues as
    // generation two with the prompt as its dispatch envelope.
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 0);
    backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id,
                action: EmployeeControl::Prompt {
                    prompt: "try again".into(),
                    delivery: Some(AgentPromptDelivery::Interrupt),
                },
            },
            &EventSink::detached(),
        )
        .unwrap();
    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Queued);
    assert!(!employee.expired());
    let ticket = employee.ticket.as_ref().unwrap();
    assert_eq!(ticket.generation, 2);
    // The session already ran — the revive prompt replays as a turn,
    // not as a fresh envelope.
    assert_eq!(ticket.pending_prompts, vec!["try again".to_owned()]);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// `goddard-agent prompt` — a human's `agent prompt` request, not a
/// roster `control` — aimed at an expired employee takes the same
/// re-entry path: requeue for admission, resume the parked transcript.
/// It must not reach a provider launch, which the expired record
/// refuses.
#[test]
fn an_agent_prompt_to_an_expired_employee_requeues_it() {
    use waku_protocol::boss::EmployeeLifecycle;
    let root = std::env::temp_dir().join(format!("agent-revive-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    let mut settings = backend.settings.get();
    settings.agent_tools_enabled = true;
    backend.settings.replace(settings).unwrap();
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);

    // The first summon grants and fails at launch — expired record.
    backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "revive",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap_err();
    let session_id = backend
        .task_state
        .lock()
        .sessions
        .iter()
        .find(|session| session.id != boss)
        .unwrap()
        .id;
    assert!(backend.boss.employee(session_id).unwrap().expired());

    // Close the pool, then prompt the expired employee — it queues as
    // generation two with the prompt parked on the ticket.
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 0);
    backend
        .agent_prompt(
            None,
            Some(session_id),
            None,
            None,
            "keep going".into(),
            AgentPromptDelivery::Interrupt,
            EventSink::detached(),
        )
        .unwrap();
    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Queued);
    assert!(!employee.expired());
    assert_eq!(
        employee.ticket.as_ref().unwrap().pending_prompts,
        vec!["keep going".to_owned()]
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// `resume` re-admits the expired ticket through the ordinary queue:
/// the synthesized prompt names the interruption it answers, the
/// ticket counts the resume against that cause, and the record's
/// expiry clears with the rest of the old admission's flags.
#[test]
fn a_resume_requeues_the_expired_employee_with_its_cause() {
    use waku_protocol::boss::{BossOperation, EmployeeLifecycle, ExpiryCause};
    let root = std::env::temp_dir().join(format!("boss-resume-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);

    // The first summon grants and fails at launch — expired record
    // classified `failed`.
    backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "revive",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap_err();
    let session_id = backend
        .task_state
        .lock()
        .sessions
        .iter()
        .find(|session| session.id != boss)
        .unwrap()
        .id;
    assert_eq!(
        backend
            .boss
            .employee(session_id)
            .unwrap()
            .expiry
            .unwrap()
            .cause,
        ExpiryCause::Failed
    );

    // Close the pool so the resume waits in the queue where the
    // ticket's adjustments are readable.
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 0);
    backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Resume { session_id },
            &EventSink::detached(),
        )
        .unwrap();
    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Queued);
    assert!(!employee.expired());
    assert!(employee.expiry.is_none());
    let ticket = employee.ticket.as_ref().unwrap();
    assert_eq!(ticket.generation, 2);
    assert_eq!(ticket.resume_count, 1);
    assert_eq!(ticket.last_resumed_cause, Some(ExpiryCause::Failed));
    assert_eq!(ticket.interruptions.len(), 1);
    let prompt = ticket.pending_prompts.first().unwrap();
    assert!(prompt.contains("interrupted"), "{prompt}");
    assert!(prompt.contains("failed turn"), "{prompt}");
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// A session-archived employee stays off clients' sidebars, so the resume
/// clears the flag ahead of re-admission — the row returns with the roster
/// push rather than staying filed under the archive.
#[test]
fn a_resume_unarchives_the_employee_session_first() {
    use waku_protocol::boss::BossOperation;
    let root = std::env::temp_dir().join(format!("boss-resume-unarchive-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "revive",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap_err();
    let session_id = backend
        .task_state
        .lock()
        .sessions
        .iter()
        .find(|session| session.id != boss)
        .unwrap()
        .id;
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == session_id)
            .unwrap();
        session.archived_at = Some(crate::model::unix_time());
        backend.task_store.save(&mut state).unwrap();
    }
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 0);
    backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Resume { session_id },
            &EventSink::detached(),
        )
        .unwrap();
    assert!(
        backend
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .unwrap()
            .archived_at
            .is_none()
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// A re-admitted employee's shell keeps its last admission's terminal
/// status — a failed verdict would ride the sidebar row past resume until
/// the next prompt lands, so dispatch marks the shell connecting while
/// the new turn spins up.
#[test]
fn a_resumed_employee_reads_connecting_once_dispatched() {
    use waku_protocol::boss::{BossOperation, EmployeeSettle};
    let root = std::env::temp_dir().join(format!("boss-resume-active-{}", Uuid::new_v4()));
    let (backend, supervisor, employee_id, _parent, _child) = employee_finish_fixture(&root);
    // The finished shell carries its failed verdict into the expiry —
    // the state a sidebar row reads for any non-queued employee.
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == employee_id)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        session.status = SessionStatus::Failed;
        backend.task_store.save(&mut state).unwrap();
    }
    backend
        .finish_boss_employee(employee_id, false, EmployeeSettle::Restarted)
        .unwrap();
    assert!(backend.boss.employee(employee_id).unwrap().expired());
    // Close the model pool so the requeue parks — the dispatch boundary is
    // exercised directly rather than racing the synchronous scheduler.
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == employee_id)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        session.model = Some("gpt-5.5".into());
        backend.task_store.save(&mut state).unwrap();
    }
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 0);
    backend
        .handle_boss_operation(
            Some(supervisor),
            BossOperation::Resume {
                session_id: employee_id,
            },
            &EventSink::detached(),
        )
        .unwrap();
    let employee = backend.boss.employee(employee_id).unwrap();
    // Before dispatch, clients must already see this employee as live,
    // with queued presentation rather than its previous terminal verdict.
    assert_eq!(
        employee.lifecycle(),
        waku_protocol::boss::EmployeeLifecycle::Queued
    );
    assert!(!employee.expired());
    let mut ticket = employee.ticket.clone().unwrap();
    // The prompt envelope needs the daemon's bound agent surface, which a
    // test backend does not have — the shell-status write happens before
    // the envelope queues anyway.
    ticket.prompt.clear();
    ticket.pending_prompts.clear();
    backend.dispatch_employee(&employee, &ticket).unwrap();
    let session = {
        let mut state = backend.task_state.lock();
        let index = state
            .sessions
            .iter()
            .position(|session| session.id == employee_id)
            .unwrap();
        backend
            .task_store
            .hydrate(&mut state.sessions[index])
            .unwrap();
        state.sessions[index].clone()
    };
    assert_eq!(session.status, SessionStatus::Connecting);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// Resume is for expired records — a queued or working employee takes
/// its next input as a prompt, not a revive.
#[test]
fn a_resume_refuses_a_live_employee() {
    use waku_protocol::boss::BossOperation;
    let root = std::env::temp_dir().join(format!("boss-resume-live-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 0);
    backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "still queued",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap();
    let session_id = backend
        .task_state
        .lock()
        .sessions
        .iter()
        .find(|session| session.id != boss)
        .unwrap()
        .id;
    let error = backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Resume { session_id },
            &EventSink::detached(),
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("still live"), "{error:#}");
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// The adopted-worktree refusal survives resume: a finished employee
/// whose checkout a later summon owns comes back as an error, not a
/// resume into somebody else's worktree.
#[test]
fn a_resume_refuses_an_adopted_worktree() {
    use waku_protocol::boss::{BossOperation, EmployeeSettle};
    let root = std::env::temp_dir().join(format!("boss-resume-adopted-{}", Uuid::new_v4()));
    let (backend, supervisor, employee_id, _parent, _child) = employee_finish_fixture(&root);
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == employee_id)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        session.workspace = crate::model::SessionWorkspace::Worktree {
            path: root.join("worktree"),
            name: "worktree".into(),
            branch: Some("wip".into()),
            base_branch: Some("main".into()),
            adopted_by: Some(Uuid::new_v4()),
            borrowed: false,
        };
        backend.task_store.save(&mut state).unwrap();
    }
    backend
        .finish_boss_employee(employee_id, false, EmployeeSettle::Restarted)
        .unwrap();
    let error = backend
        .handle_boss_operation(
            Some(supervisor),
            BossOperation::Resume {
                session_id: employee_id,
            },
            &EventSink::detached(),
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("adopted"), "{error:#}");
    let _ = std::fs::remove_dir_all(root);
}

/// A restart resume leads with its synthesized "verify and continue"
/// note — prompts parked in the session queue at expiry survive behind
/// it in order, none lost or duplicated, so the employee re-establishes
/// the state of its partial work before any queued instruction runs.
#[test]
fn a_restart_resume_leads_with_the_continuation_note() {
    use waku_protocol::boss::{BossOperation, EmployeeLifecycle, ExpiryCause};
    let root = std::env::temp_dir().join(format!("boss-resume-parked-{}", Uuid::new_v4()));
    let (mut backend, supervisor, employee_id, _parent, _child) = employee_finish_fixture(&root);
    // Pin a model so the synthesized ticket takes a pool the test
    // can close.
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == employee_id)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        session.model = Some("gpt-5.5".into());
        backend.task_store.save(&mut state).unwrap();
    }
    backend
        .agent
        .note_driver_event(employee_id, &DriverEvent::TurnStarted);
    // Seed legacy persisted queue entries without applying new Boss routing.
    for prompt in ["queued while working", "second follow-up"] {
        backend
            .queue_agent_prompt(
                employee_id,
                prompt.into(),
                Some(supervisor),
                &EventSink::detached(),
            )
            .unwrap();
    }
    // Reopen the persisted Boss document, as daemon startup does — the
    // working employee is restart-interrupted and recovery expires it.
    backend.boss = Arc::new(crate::boss::BossService::open(root.join("boss")).unwrap());
    let (recover, pending) = crossbeam_channel::bounded(1);
    backend.boss.set_recover_employee(Arc::new(move |id| {
        recover.send(id).unwrap();
        Ok(())
    }));
    backend.boss.recover_interrupted();
    assert_eq!(
        pending
            .recv_timeout(std::time::Duration::from_secs(1))
            .unwrap(),
        employee_id
    );
    backend.recover_boss_employee(employee_id).unwrap();
    let employee = backend.boss.employee(employee_id).unwrap();
    assert!(employee.expired());
    assert_eq!(employee.expiry.unwrap().cause, ExpiryCause::Restarted);
    // Close the pool so the resume queues instead of dispatching —
    // the parked prompts and the resume note read off the ticket.
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 0);
    backend
        .handle_boss_operation(
            Some(supervisor),
            BossOperation::Resume {
                session_id: employee_id,
            },
            &EventSink::detached(),
        )
        .unwrap();
    let employee = backend.boss.employee(employee_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Queued);
    let pending = &employee.ticket.as_ref().unwrap().pending_prompts;
    assert_eq!(pending.len(), 3, "{pending:?}");
    assert!(pending[0].contains("interrupted"), "{}", pending[0]);
    assert!(pending[0].contains("daemon restart"), "{}", pending[0]);
    assert_eq!(pending[1], "queued while working");
    assert_eq!(pending[2], "second follow-up");
    let _ = std::fs::remove_dir_all(root);
}

/// The app's Resume button issues the op as the human — no boss session
/// behind the call. A supervisor stop ends only the admission it cut, so
/// the employee re-admits in place with its cancelled mark cleared.
#[test]
fn a_human_resume_requeues_a_stopped_employee() {
    use waku_protocol::boss::{BossOperation, EmployeeControl, EmployeeLifecycle, ExpiryCause};
    let root = std::env::temp_dir().join(format!("boss-resume-stopped-{}", Uuid::new_v4()));
    let (backend, supervisor, employee_id, _parent, _child) = employee_finish_fixture(&root);
    // Pin a model so the synthesized ticket queues under a closed pool —
    // the requeue's adjustments stay readable instead of dispatching.
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == employee_id)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        session.model = Some("gpt-5.5".into());
        backend.task_store.save(&mut state).unwrap();
    }
    backend
        .handle_boss_operation(
            Some(supervisor),
            BossOperation::Control {
                session_id: employee_id,
                action: EmployeeControl::Stop,
            },
            &EventSink::detached(),
        )
        .unwrap();
    let stopped = backend.boss.employee(employee_id).unwrap();
    assert!(stopped.expired() && stopped.cancelled);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 0);
    backend
        .handle_boss_operation(
            None,
            BossOperation::Resume {
                session_id: employee_id,
            },
            &EventSink::detached(),
        )
        .unwrap();
    let employee = backend.boss.employee(employee_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Queued);
    assert!(!employee.expired() && !employee.cancelled);
    let ticket = employee.ticket.as_ref().unwrap();
    assert_eq!(ticket.resume_count, 1);
    assert_eq!(ticket.last_resumed_cause, Some(ExpiryCause::Stopped));
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// A parked prompt is unfinished work, not a finish: a `TurnFinished`
/// arriving with the queue still full drains the entry into a fresh
/// prompt and the employee stays live. Only the next finish — queue
/// empty — settles the record.
#[test]
fn an_employee_with_parked_prompts_drains_instead_of_expiring() {
    use waku_protocol::boss::ExpiryCause;
    let root = std::env::temp_dir().join(format!("boss-drain-{}", Uuid::new_v4()));
    let (backend, supervisor, employee_id, _parent, child_capture) = employee_finish_fixture(&root);
    // The settle's finish rides the callback `start_automations` binds
    // in production — wire it directly so `note_settled` expires.
    let backend = Arc::new(backend);
    backend.bind_boss_finish_callback();
    let runtime_id = backend
        .sessions
        .lock()
        .get(&employee_id)
        .unwrap()
        .runtime_id;
    // The follow-up lands mid-turn, so it parks in the prompt queue.
    backend
        .agent
        .note_driver_event(employee_id, &DriverEvent::TurnStarted);
    // Seed a legacy persisted queue entry without applying new Boss routing.
    backend
        .queue_agent_prompt(
            employee_id,
            "queued while working".into(),
            Some(supervisor),
            &EventSink::detached(),
        )
        .unwrap();
    assert!(backend.agent.has_queued(employee_id));

    let forward = |feed: &[DriverEvent]| {
        let events = EventSink::detached().begin_session_runtime(employee_id, runtime_id);
        let (driver_events, event_receiver) = driver::test_event_channel();
        for event in feed {
            driver_events.send(event.clone()).unwrap();
        }
        drop(driver_events);
        forward_driver_events(
            employee_id,
            runtime_id,
            event_receiver,
            events,
            DriverHandle::from_control(child_capture.clone()),
            backend.agent.clone(),
            backend.task_state.clone(),
            backend.task_store.clone(),
            backend.sessions.clone(),
            backend.runtime_lifecycles.clone(),
            backend.automations.clone(),
            backend.boss.clone(),
            backend.auto_prompts.clone(),
            backend.repo_maps.clone(),
            backend.data_dir.clone(),
        );
    };
    forward(&[DriverEvent::TurnFinished {
        success: true,
        summary: None,
        summary_i18n: None,
    }]);

    // The parked prompt delivered to the live employee — no settle,
    // no expiry, nothing left parked.
    let employee = backend.boss.employee(employee_id).unwrap();
    assert!(!employee.expired());
    assert!(!backend.agent.has_queued(employee_id));
    assert!(
        child_capture
            .prompts
            .lock()
            .iter()
            .any(|prompt| prompt.contains("queued while working")),
        "{:?}",
        child_capture.prompts.lock()
    );

    // Queue empty now — the next finish is a real settle. The expiry
    // itself runs off the forwarder on the finish callback's thread.
    forward(&[
        DriverEvent::TurnStarted,
        DriverEvent::TurnFinished {
            success: true,
            summary: None,
            summary_i18n: None,
        },
    ]);
    let expired = (0..400).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(5));
        backend
            .boss
            .employee(employee_id)
            .is_some_and(|employee| employee.expired())
    });
    assert!(expired, "the empty-queue settle expired the employee");
    let employee = backend.boss.employee(employee_id).unwrap();
    assert_eq!(
        employee.expiry.as_ref().unwrap().cause,
        ExpiryCause::Finished
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// An expiry that lands mid-turn does not read as a user's stop: the
/// turn record attributes the interruption to the daemon and the
/// transcript carries the "Turn interrupted — …" row naming the cause.
#[test]
fn an_interrupted_expiry_attributes_the_turn_and_names_the_cause() {
    use waku_protocol::boss::EmployeeSettle;
    use waku_protocol::model::{TranscriptNotice, TranscriptNoticeStatus, TurnInterruption};
    let root = std::env::temp_dir().join(format!("boss-interrupt-{}", Uuid::new_v4()));
    let (backend, _supervisor, employee_id, _parent, _child) = employee_finish_fixture(&root);
    // Reopen a turn so the restart settle lands mid-work.
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == employee_id)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        session.begin_turn("still running when the daemon restarted");
        backend.task_store.save(&mut state).unwrap();
    }
    backend
        .finish_boss_employee(employee_id, false, EmployeeSettle::Restarted)
        .unwrap();
    let state = backend.task_state.lock();
    let session = state
        .sessions
        .iter()
        .find(|session| session.id == employee_id)
        .unwrap();
    let turn = session.turns.last().unwrap();
    assert_eq!(turn.status, TurnStatus::Interrupted);
    assert_eq!(turn.interruption, Some(TurnInterruption::Daemon));
    let notice = session
        .messages
        .iter()
        .find(|message| {
            matches!(
                &message.notice,
                Some(TranscriptNotice::Status {
                    kind: TranscriptNoticeStatus::Interrupted,
                })
            )
        })
        .expect("the interruption wrote a notice row");
    assert!(
        notice.content.contains("daemon restarted"),
        "{}",
        notice.content
    );
    drop(state);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// A steer carrying `jobTitle` retitles the job as it requeues —
/// bookkeeping on the roster record, not a queued prompt; a steer
/// without one leaves the label alone.
#[test]
fn a_redirecting_steer_retitles_the_resumed_employee() {
    use waku_protocol::boss::{BossOperation, EmployeeControl, EmployeeLifecycle};
    let root = std::env::temp_dir().join(format!("steer-retitle-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);

    // The first summon grants and fails at launch — expired record.
    backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "revive",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap_err();
    let session_id = backend
        .task_state
        .lock()
        .sessions
        .iter()
        .find(|session| session.id != boss)
        .unwrap()
        .id;
    assert_eq!(
        backend.boss.employee(session_id).unwrap().job_title,
        "revive"
    );

    // Close the pool, then steer the expired employee with a new
    // title — it requeues with the steer as a parked prompt and the
    // roster record relabels.
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 0);
    let control = |action: EmployeeControl| {
        backend.handle_boss_operation(
            Some(boss),
            BossOperation::Control { session_id, action },
            &EventSink::detached(),
        )
    };
    control(EmployeeControl::Steer {
        prompt: "redirect: review the patch instead".into(),
        job_title: Some("Patch review".into()),
    })
    .unwrap();
    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Queued);
    assert_eq!(employee.job_title, "Patch review");
    assert_eq!(
        employee.ticket.as_ref().unwrap().pending_prompts,
        vec!["redirect: review the patch instead".to_owned()]
    );

    // Expire it again and steer without a title — the label stays.
    control(EmployeeControl::Stop).unwrap();
    control(EmployeeControl::Steer {
        prompt: "one more pass".into(),
        job_title: None,
    })
    .unwrap();
    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Queued);
    assert_eq!(employee.job_title, "Patch review");

    // An empty title is rejected — the steer never queued.
    control(EmployeeControl::Stop).unwrap();
    assert!(
        control(EmployeeControl::Steer {
            prompt: "bad retitle".into(),
            job_title: Some("   ".into()),
        })
        .is_err()
    );
    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.job_title, "Patch review");
    assert_eq!(
        employee.ticket.as_ref().unwrap().pending_prompts,
        vec![
            "redirect: review the patch instead".to_owned(),
            "one more pass".to_owned()
        ]
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// `requestId` dedupes retries: same request returns the same
/// employee; a mutated request with the id is rejected.
#[test]
fn a_request_id_retries_the_same_admission() {
    use waku_protocol::boss::{BossOperation, EmployeeLifecycle};
    let root = std::env::temp_dir().join(format!("summon-dedupe-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");

    let request_id = Uuid::new_v4();
    let mut op = summon_op(
        &backend,
        &root,
        "first",
        ProviderKind::Codex,
        Some("gpt-5.5"),
    );
    if let BossOperation::Summon {
        request_id: slot, ..
    } = &mut op
    {
        *slot = Some(request_id);
    }
    let waku_protocol::boss::BossResult::Summoned {
        session_id, state, ..
    } = backend
        .handle_boss_operation(Some(boss), op.clone(), &EventSink::detached())
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(state, EmployeeLifecycle::Queued);

    // Same request id + same payload: the retry returns the ticket,
    // not a second employee.
    let waku_protocol::boss::BossResult::Summoned {
        session_id: retried,
        ..
    } = backend
        .handle_boss_operation(Some(boss), op, &EventSink::detached())
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(retried, session_id);
    assert_eq!(backend.boss.document().employees.len(), 1);

    // Same id, different ask: a genuine mismatch errors.
    let mut altered = summon_op(
        &backend,
        &root,
        "different",
        ProviderKind::Codex,
        Some("gpt-5.5"),
    );
    if let BossOperation::Summon {
        request_id: slot, ..
    } = &mut altered
    {
        *slot = Some(request_id);
    }
    assert!(
        backend
            .handle_boss_operation(Some(boss), altered, &EventSink::detached())
            .is_err()
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// Durable tickets survive a daemon restart: the reopened document
/// still queues the employee (it never lands on the interrupted
/// list), with the goal, group, priority, and parked prompts intact.
#[test]
fn queued_tickets_survive_restart_with_their_goals() {
    use waku_protocol::boss::{BossOperation, EmployeeControl, EmployeeLifecycle};
    let root = std::env::temp_dir().join(format!("summon-restart-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");

    let goal = backend
        .boss
        .create_outcome(None, "Keep the queue durable", "tickets survive")
        .unwrap()
        .id;
    let mut op = summon_op(
        &backend,
        &root,
        "restart",
        ProviderKind::Codex,
        Some("gpt-5.5"),
    );
    if let BossOperation::Summon {
        outcome_id,
        group_id,
        priority,
        ..
    } = &mut op
    {
        *outcome_id = Some(goal);
        *group_id = Some("wave-1".into());
        *priority = Some(5);
    }
    let waku_protocol::boss::BossResult::Summoned { session_id, .. } = backend
        .handle_boss_operation(Some(boss), op, &EventSink::detached())
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id,
                action: EmployeeControl::Prompt {
                    prompt: "queued follow-up".into(),
                    delivery: Some(AgentPromptDelivery::Interrupt),
                },
            },
            &EventSink::detached(),
        )
        .unwrap();

    let reopened = crate::boss::BossService::open(root.join("boss")).unwrap();
    let employee = reopened.employee(session_id).unwrap();
    assert_eq!(employee.lifecycle(), EmployeeLifecycle::Queued);
    assert!(!employee.expired());
    let ticket = employee.ticket.as_ref().unwrap();
    assert_eq!(ticket.outcome_id, Some(goal));
    assert_eq!(ticket.group_id.as_deref(), Some("wave-1"));
    assert_eq!(ticket.priority, Some(5));
    assert_eq!(ticket.pending_prompts, vec!["queued follow-up".to_owned()]);
    // The record is not interrupted — a queued ticket holds nothing
    // to clean up, so the roster reads it straight after reopening.
    assert!(reopened.require_active(session_id).is_ok());
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// A reminder whose delivery fails after its chip mirrors still counts as
/// queued: the parked copy drains through the ordinary queue, so the batch
/// marks and a rescan cannot stack a duplicate per pass — the regression
/// behind the repeated "no active assignment" prompts, which piled one
/// chip per scheduler tick while the Boss runtime was down and then
/// delivered in a burst.
#[test]
fn outcome_reminder_parks_once_and_marks_despite_delivery_failure() {
    use waku_protocol::boss::OutcomeWait;
    let root = std::env::temp_dir().join(format!("outcome-reminder-{}", Uuid::new_v4()));
    let (mut backend, boss) = surface_test_backend(&root);
    backend.boss.set_session_id(boss).unwrap();
    backend.set_daemon_address("http://127.0.0.1:1".into());
    backend.runtime_test_cli = Some("/usr/bin/true".into());
    let mut daemon_settings = backend.settings.get();
    daemon_settings
        .provider_binary_overrides
        .insert(ProviderKind::Codex, stub_binary(&root, "codex-stub"));
    backend.settings.replace(daemon_settings).unwrap();
    // The boss chat owns no live runtime and every spawn attempt fails —
    // the window the repeated reminders rode.
    backend.runtime_test_start = Some(Arc::new(|_, _, _| {
        Err(anyhow::anyhow!("provider launch down"))
    }));
    backend.runtime_test_forward = Some(Arc::new(|name, forward| {
        std::thread::Builder::new().name(name).spawn(forward)
    }));

    let parked = || -> Vec<Uuid> {
        backend
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|session| session.id == boss)
            .unwrap()
            .queued_messages
            .iter()
            .map(|entry| entry.id)
            .collect()
    };
    let last_reminder = || {
        backend
            .boss
            .document()
            .outcomes
            .iter()
            .map(|task| task.last_reminder.clone())
            .collect::<Vec<_>>()
    };

    let task = backend
        .boss
        .create_outcome(None, "Keep reminders honest", "one nudge per period")
        .unwrap();
    let now = waku_protocol::model::unix_time();
    let grace = waku_protocol::boss::OUTCOME_UNATTENDED_GRACE;

    // The first scan only arms the grace clock — nothing queues.
    backend.deliver_outcome_reminders(now).unwrap();
    assert!(parked().is_empty());

    // Grace lapsed: the chip mirrors durably, the spawn fails, and the
    // batch still marks — the parked copy owns eventual delivery.
    let due = now + grace + 1;
    assert!(backend.deliver_outcome_reminders(due).is_err());
    assert_eq!(parked().len(), 1);
    assert!(last_reminder()[0].is_some(), "the parked nudge is marked");

    // Repeated ticks over an unchanged set are no-ops however far the
    // elapsed label drifts — the deterministic batch id dedupes the
    // enqueue itself.
    backend.deliver_outcome_reminders(due + 60).unwrap();
    backend.deliver_outcome_reminders(due + 120).unwrap();
    assert_eq!(parked().len(), 1, "a failed drain cannot stack duplicates");

    // A recorded wait suppresses; clearing it re-arms a fresh period that
    // parks under a different queue identity.
    backend
        .boss
        .set_outcome_waiting(
            None,
            task.id,
            Some(OutcomeWait::Dependency {
                note: "awaiting review".into(),
                recorded_at: None,
            }),
            None,
        )
        .unwrap();
    backend.deliver_outcome_reminders(due + 180).unwrap();
    assert_eq!(parked().len(), 1);
    backend
        .boss
        .set_outcome_waiting(None, task.id, None, None)
        .unwrap();
    let rearmed = due + 240;
    backend.deliver_outcome_reminders(rearmed).unwrap();
    assert_eq!(parked().len(), 1, "still inside the fresh grace period");
    assert!(
        backend
            .deliver_outcome_reminders(rearmed + grace + 1)
            .is_err()
    );
    let chips = parked();
    assert_eq!(chips.len(), 2);
    assert_ne!(chips[0], chips[1], "a new unattended period re-reminds");

    // Reopening the boss document — the restart path — keeps the marks
    // and the parked chips: nothing re-enqueues.
    backend.boss = Arc::new(crate::boss::BossService::open(root.join("boss")).unwrap());
    backend
        .deliver_outcome_reminders(rearmed + grace + 120)
        .unwrap();
    assert_eq!(parked().len(), 2);

    // Restart loses the memory queue; durable references must still discard
    // the first period and deliver only the reminder for the current period.
    backend.agent.clear_session(boss);
    let capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        boss,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(capture.clone()),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.clone(),
        },
    );
    let reminders = || -> usize {
        backend
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|session| session.id == boss)
            .unwrap()
            .messages
            .iter()
            .filter(|message| message.content.contains("no active assignment"))
            .count()
    };
    backend.deliver_pending_agent_prompts();
    assert_eq!(reminders(), 1);
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == boss)
            .unwrap();
        session.finish_active_turn(TurnStatus::Completed);
    }
    backend.deliver_pending_agent_prompts();
    assert_eq!(reminders(), 1, "the obsolete period must never deliver");
    assert!(parked().is_empty());
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// Eligibility changes while the Boss is busy must reach both the durable
/// transcript and provider boundary after restart, including mixed batches.
#[test]
fn outcome_reminder_revalidates_parked_batches_after_restart() {
    use waku_protocol::boss::{EmployeeGoal, OutcomeState, OutcomeWait};
    for keep_unattended in [false, true] {
        let root = std::env::temp_dir().join(format!("reminder-stale-{}", Uuid::new_v4()));
        let (backend, boss) = surface_test_backend(&root);
        backend.boss.set_session_id(boss).unwrap();
        backend
            .agent
            .note_driver_event(boss, &DriverEvent::TurnStarted);
        let mut tasks = Vec::new();
        for title in [
            "Assigned meanwhile",
            "Waiting meanwhile",
            "Completed meanwhile",
            "Still unattended",
        ] {
            tasks.push(
                backend
                    .boss
                    .create_outcome(None, title, "verified")
                    .unwrap(),
            );
        }
        let now = crate::model::unix_time();
        backend.deliver_outcome_reminders(now).unwrap();
        backend
            .deliver_outcome_reminders(now + waku_protocol::boss::OUTCOME_UNATTENDED_GRACE + 1)
            .unwrap();
        {
            let state = backend.task_state.lock();
            let queued = &state
                .sessions
                .iter()
                .find(|session| session.id == boss)
                .unwrap()
                .queued_messages;
            assert_eq!(queued.len(), 1);
            assert_eq!(queued[0].outcome_reminder.len(), 4);
        }
        let assignment = backend
            .boss
            .assignment_admission(Some(tasks[0].id), None, false, None, Vec::new(), None)
            .unwrap()
            .unwrap();
        let persona = backend.boss.document().personas[0].id;
        let mut employee = backend
            .boss
            .prepare_employee(
                boss,
                Some(persona),
                "Review".into(),
                None,
                false,
                EmployeeGoal::Errand,
                None,
            )
            .unwrap();
        employee.assignment = Some(assignment);
        backend.boss.add_employee(employee).unwrap();
        backend
            .boss
            .set_outcome_waiting(
                None,
                tasks[1].id,
                Some(OutcomeWait::Dependency {
                    note: "review pending".into(),
                    recorded_at: None,
                }),
                None,
            )
            .unwrap();
        backend
            .boss
            .set_outcome_state(
                None,
                tasks[2].id,
                OutcomeState::Completed,
                Some("verified".into()),
            )
            .unwrap();
        if !keep_unattended {
            backend
                .boss
                .set_outcome_state(None, tasks[3].id, OutcomeState::Cancelled, None)
                .unwrap();
        }
        if !keep_unattended {
            // Legacy queued alerts have no IDs and cannot be safely replayed.
            mirror_agent_queued_prompt(
                &backend.task_state,
                &backend.task_store,
                boss,
                Uuid::new_v4(),
                &format!("{}• obsolete legacy task", summon::OUTCOME_REMINDER_HEADER),
                None,
                false,
                None,
            )
            .unwrap();
        }
        // Do not scan again: delivery itself must detect the changed state.
        backend.agent.clear_session(boss);
        *backend.task_state.lock() = backend.task_store.load().unwrap();
        let capture = Arc::new(CaptureDriver::default());
        let driver = DriverHandle::from_control(capture.clone());
        backend.sessions.lock().insert(
            boss,
            runtime_generation_entry(Uuid::new_v4(), capture.clone(), &root),
        );
        backend
            .drain_agent_queue(boss, &driver, &EventSink::detached())
            .unwrap();
        let state = backend.task_state.lock();
        let session = state
            .sessions
            .iter()
            .find(|session| session.id == boss)
            .unwrap();
        assert!(session.queued_messages.is_empty());
        let reminders: Vec<_> = session
            .messages
            .iter()
            .filter(|message| message.content.starts_with(summon::OUTCOME_REMINDER_HEADER))
            .collect();
        assert_eq!(reminders.len(), usize::from(keep_unattended));
        let prompts = capture.prompts.lock();
        assert_eq!(prompts.len(), usize::from(keep_unattended));
        if keep_unattended {
            let provider_reminder = prompts[0]
                .split_once(summon::OUTCOME_REMINDER_HEADER)
                .unwrap()
                .1;
            for text in [reminders[0].content.as_str(), provider_reminder] {
                assert!(text.contains("Still unattended"));
                for stale in [
                    "Assigned meanwhile",
                    "Waiting meanwhile",
                    "Completed meanwhile",
                ] {
                    assert!(!text.contains(stale), "stale task reached delivery: {text}");
                }
            }
        }
        drop(prompts);
        drop(state);
        drop(backend);
        let _ = std::fs::remove_dir_all(root);
    }
}

/// A refresh must not resurrect a reminder the retired chat already held:
/// the batch id is session-independent and the landed check spans the
/// rotation lineage, so a rescan on the successor marks instead of
/// minting a second copy — the zombie "no active assignment" prompts the
/// user saw after every Boss refresh. `delivered` covers a batch whose
/// transcript row landed while its reminded mark never wrote; `parked`
/// covers the chip the incident fence carried over.
#[test]
fn outcome_reminder_dedupes_across_boss_rotation() {
    use waku_boss::rotation_continuity::ContinuityLedger;
    for delivered in [false, true] {
        let root = std::env::temp_dir().join(format!("reminder-rotation-{}", Uuid::new_v4()));
        let (mut backend, _) = surface_test_backend(&root);
        let predecessor = rotation_boss(&backend);
        backend.set_daemon_address("http://127.0.0.1:1".into());
        backend.runtime_test_cli = Some("/usr/bin/true".into());
        let mut daemon_settings = backend.settings.get();
        daemon_settings
            .provider_binary_overrides
            .insert(ProviderKind::Codex, stub_binary(&root, "codex-stub"));
        backend.settings.replace(daemon_settings).unwrap();
        // The boss chat owns no live runtime and every spawn attempt fails —
        // reminder deliveries can only park.
        backend.runtime_test_start = Some(Arc::new(|_, _, _| {
            Err(anyhow::anyhow!("provider launch down"))
        }));

        let task = backend
            .boss
            .create_outcome(None, "Keep reminders honest", "one nudge per period")
            .unwrap();
        let now = waku_protocol::model::unix_time();
        let grace = waku_protocol::boss::OUTCOME_UNATTENDED_GRACE;
        // The first scan arms the grace clock; nothing queues yet.
        backend.deliver_outcome_reminders(now).unwrap();
        let batch = summon::outcome_reminder_batch(&backend.boss.document().outcomes, &[task.id]);
        let text = "These tasks have no active assignment or recorded waiting reason:\n• Keep reminders honest";
        if delivered {
            // The batch row landed on the predecessor's transcript while
            // its reminded mark never wrote — the state a crashed save
            // leaves behind. The real settle recorder closes the turn and
            // idles the session so the rotation's settle gate passes.
            {
                let mut state = backend.task_state.lock();
                let session = state.session_mut(predecessor).unwrap();
                backend.task_store.hydrate(session).unwrap();
                session.adopt_submitted_prompt(text, Uuid::new_v4(), batch, None, true, None);
                backend.task_store.save(&mut state).unwrap();
            }
            record_boss_event(
                &backend.task_state,
                &backend.task_store,
                predecessor,
                &DriverEvent::TurnFinished {
                    success: true,
                    summary: None,
                    summary_i18n: None,
                },
            )
            .unwrap();
        } else {
            // Mirrored but unmarked — the state a failed mark write leaves.
            mirror_agent_queued_prompt(
                &backend.task_state,
                &backend.task_store,
                predecessor,
                batch,
                text,
                None,
                false,
                None,
            )
            .unwrap();
        }

        if delivered {
            // A settled chat rotates on the context threshold.
            let mut state = backend.task_state.lock();
            state.session_mut(predecessor).unwrap().context_usage =
                Some(crate::model::ContextUsage {
                    tokens: 76,
                    window: Some(100),
                });
            backend.task_store.save(&mut state).unwrap();
        } else {
            // A parked chip holds the settle gate — only an incident-fenced
            // refresh carries queued work onto the successor.
            ContinuityLedger::update(&root.join("boss/continuity.json"), |ledger| {
                ledger.record_compaction_incident(predecessor, now, "provider compaction");
            })
            .unwrap();
        }
        install_legacy_boss_rotation(&backend, now + 1).unwrap();
        let successor = backend.boss.identity_and_session().1.unwrap();
        assert_ne!(successor, predecessor);

        // The rescan sees the identical batch — the parked chip or the
        // delivered row on the retired chat both count as landed — and
        // only marks; nothing new queues and nothing new is written.
        backend.deliver_outcome_reminders(now + grace + 2).unwrap();
        let successor_detail = backend
            .task_store
            .load_session_detail(successor)
            .unwrap()
            .unwrap();
        assert_eq!(
            successor_detail
                .queued_messages
                .iter()
                .filter(|queued| queued.id == batch)
                .count(),
            usize::from(!delivered),
            "the parked chip carries; a delivered one must not re-park"
        );
        assert!(
            successor_detail
                .queued_messages
                .iter()
                .all(|queued| queued.id == batch),
            "no second reminder may park on the successor"
        );
        assert!(
            successor_detail
                .messages
                .iter()
                .all(|message| !message.content.contains("no active assignment")),
            "no reminder may be written to the successor transcript"
        );
        let outcome = &backend.boss.document().outcomes[0];
        assert!(
            outcome.last_reminder.is_some(),
            "the landed batch still marks — the cadence is preserved"
        );
        drop(backend);
        let _ = std::fs::remove_dir_all(root);
    }
}

/// A recorded wait or a live assignment covers a task end to end — the
/// reminder never reaches the queue while either holds, and clearing the
/// cover re-arms a fresh grace period.
#[test]
fn outcome_reminder_stays_suppressed_while_wait_or_assignment_covers_it() {
    use waku_protocol::boss::{EmployeeGoal, OutcomeWait};
    let root = std::env::temp_dir().join(format!("outcome-reminder-wait-{}", Uuid::new_v4()));
    let (mut backend, boss) = surface_test_backend(&root);
    backend.boss.set_session_id(boss).unwrap();
    backend.set_daemon_address("http://127.0.0.1:1".into());
    backend.runtime_test_cli = Some("/usr/bin/true".into());
    let mut daemon_settings = backend.settings.get();
    daemon_settings
        .provider_binary_overrides
        .insert(ProviderKind::Codex, stub_binary(&root, "codex-stub"));
    backend.settings.replace(daemon_settings).unwrap();
    // The spawn failure is armed so an enqueue attempt would surface, but
    // suppression means none is made.
    backend.runtime_test_start = Some(Arc::new(|_, _, _| {
        Err(anyhow::anyhow!("provider launch down"))
    }));

    let parked = || -> usize {
        backend
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|session| session.id == boss)
            .unwrap()
            .queued_messages
            .len()
    };
    let task = backend
        .boss
        .create_outcome(None, "Stay quiet while covered", "coverage suppresses")
        .unwrap();
    let now = waku_protocol::model::unix_time();
    let grace = waku_protocol::boss::OUTCOME_UNATTENDED_GRACE;

    // A dependency wait shields the task before the grace clock starts.
    backend
        .boss
        .set_outcome_waiting(
            None,
            task.id,
            Some(OutcomeWait::Dependency {
                note: "awaiting review".into(),
                recorded_at: None,
            }),
            None,
        )
        .unwrap();
    backend.deliver_outcome_reminders(now).unwrap();
    backend.deliver_outcome_reminders(now + grace + 1).unwrap();
    assert_eq!(parked(), 0, "a recorded wait never queues a reminder");

    // Clearing the wait re-arms; a live assignment then takes over the
    // cover — no chip appears while it stands.
    backend
        .boss
        .set_outcome_waiting(None, task.id, None, None)
        .unwrap();
    let rearmed = now + 2 * grace + 2;
    backend.deliver_outcome_reminders(rearmed).unwrap();
    let assignment = backend
        .boss
        .assignment_admission(Some(task.id), None, false, None, Vec::new(), None)
        .unwrap()
        .unwrap();
    let persona = backend.boss.document().personas[0].id;
    let mut employee = backend
        .boss
        .prepare_employee(
            boss,
            Some(persona),
            "Review the result".into(),
            None,
            false,
            EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    employee.assignment = Some(assignment);
    let employee_id = employee.session_id;
    backend.boss.add_employee(employee).unwrap();
    backend
        .deliver_outcome_reminders(rearmed + grace + 1)
        .unwrap();
    assert_eq!(parked(), 0, "a live assignment never queues a reminder");

    // The assignment cancelling frees the task: the next eligible stretch
    // arms a fresh period and the reminder lands once the grace lapses.
    backend.boss.mark_cancelled(employee_id).unwrap();
    let released = rearmed + grace + 2;
    backend.deliver_outcome_reminders(released).unwrap();
    assert_eq!(parked(), 0, "a fresh grace period holds the reminder");
    assert!(
        backend
            .deliver_outcome_reminders(released + grace + 1)
            .is_err()
    );
    assert_eq!(parked(), 1);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// Old dispatch outbox entries must not become supervisor prompts after
/// upgrading to silent dispatch.
#[test]
fn legacy_dispatch_notifications_are_retired_without_delivery() {
    use waku_protocol::boss::EmployeeLifecycle;
    let root = std::env::temp_dir().join(format!("summon-outbox-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);

    // Build a "working" employee without a real launch: queue the
    // ticket under a held slot, grant its reservation id, then walk
    // dispatching → working through the durable transitions.
    let (held_task, held) = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");
    let waku_protocol::boss::BossResult::Summoned { session_id, .. } = backend
        .handle_boss_operation(
            Some(boss),
            summon_op(
                &backend,
                &root,
                "notify",
                ProviderKind::Codex,
                Some("gpt-5.5"),
            ),
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    let reservation = Uuid::from_u128(session_id.as_u128() ^ 1);
    let attempt = backend
        .resource_broker()
        .unwrap()
        .try_admission(
            session_id,
            reservation,
            waku_protocol::resources::ResourceSet::default(),
            "summon dispatch".into(),
            waku_protocol::resources::AdmissionClaim {
                daemon: backend.boss.document().identity.id,
                provider: ProviderKind::Codex.id().into(),
                model: "gpt-5.5".into(),
                // One slot is held — this grant goes into the burst
                // half of the pool.
                live_limit: 1,
                hard_cap: 2,
                allow_burst: true,
                skip_wait_order: false,
            },
        )
        .unwrap();
    assert!(attempt.granted);
    assert!(
        backend
            .boss
            .mark_dispatching(session_id, 1, Some(reservation), false)
            .unwrap()
    );
    assert!(backend.boss.mark_working(session_id, 1).unwrap());
    assert_eq!(
        backend.boss.employee_lifecycle(session_id),
        Some(EmployeeLifecycle::Working)
    );
    backend
        .boss
        .outbox_push(session_id, 1, ProviderKind::Codex, "gpt-5.5".into(), None)
        .unwrap();

    // Point the supervisor at a capture driver so deliveries land
    // somewhere countable.
    let capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        boss,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(capture.clone()),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.to_path_buf(),
        },
    );
    backend.retire_dispatch_notifications();
    assert!(backend.boss.outbox_pending().is_empty());
    backend.retire_dispatch_notifications();
    assert!(capture.prompts.lock().is_empty());
    assert!(capture.steers.lock().is_empty());
    assert!(!backend.agent.has_queued(boss));
    let state = backend.task_state.lock();
    let session = state
        .sessions
        .iter()
        .find(|session| session.id == boss)
        .unwrap();
    assert!(session.queued_messages.is_empty());
    assert!(
        !session
            .messages
            .iter()
            .any(|message| message.content.contains("has started working"))
    );
    drop(state);
    let _ = (held_task, held);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn employee_dispatch_is_silent_and_batches_queued_resumption() {
    use waku_protocol::boss::{BossOperation, BossResult, EmployeeControl};
    let root = std::env::temp_dir().join(format!("summon-wake-{}", Uuid::new_v4()));
    let (backend, supervisor) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 0);
    let mut operation = summon_op(
        &backend,
        &root,
        "wake",
        ProviderKind::Codex,
        Some("gpt-5.5"),
    );
    if let BossOperation::Summon { workspace, .. } = &mut operation {
        *workspace = Some(AgentWorkspace::Local);
    }
    let BossResult::Summoned { session_id, .. } = backend
        .handle_boss_operation(Some(supervisor), operation, &EventSink::detached())
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    let supervisor_capture = Arc::new(CaptureDriver::default());
    let initial_capture = Arc::new(CaptureDriver::default());
    for (id, capture) in [
        (supervisor, supervisor_capture.clone()),
        (session_id, initial_capture.clone()),
    ] {
        backend.sessions.lock().insert(
            id,
            RuntimeEntry {
                mode: Default::default(),
                _admission: None,
                plan_gate: None,
                runtime_id: Uuid::new_v4(),
                driver: DriverHandle::from_control(capture),
                stable: None,
                last_active: std::time::Instant::now(),
                resumable: false,
                computer_use_available: false,
                provider: ProviderKind::Codex,
                cwd: root.clone(),
            },
        );
    }
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    backend
        .dispatch_queued_head(&backend.boss.employee(session_id).unwrap())
        .unwrap();
    assert_eq!(initial_capture.prompts.lock().len(), 1);
    assert!(supervisor_capture.prompts.lock().is_empty());
    assert!(supervisor_capture.steers.lock().is_empty());
    assert!(!backend.agent.has_queued(supervisor));
    let state = backend.task_state.lock();
    let session = state
        .sessions
        .iter()
        .find(|session| session.id == supervisor)
        .unwrap();
    assert!(session.queued_messages.is_empty());
    assert!(
        !session
            .messages
            .iter()
            .any(|message| message.content.contains("has started working"))
    );
    drop(state);
    backend
        .finish_boss_employee(
            session_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();

    let notices_after_finish = supervisor_capture.prompts.lock().len();
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 0, 0);
    for prompt in ["First queued check", "Second queued check"] {
        backend
            .handle_boss_operation(
                Some(supervisor),
                BossOperation::Control {
                    session_id,
                    action: EmployeeControl::Prompt {
                        prompt: prompt.into(),
                        delivery: Some(AgentPromptDelivery::Queue),
                    },
                },
                &EventSink::detached(),
            )
            .unwrap();
    }
    let resumed_capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        session_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(resumed_capture.clone()),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.clone(),
        },
    );
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    backend
        .dispatch_queued_head(&backend.boss.employee(session_id).unwrap())
        .unwrap();
    let prompts = resumed_capture.prompts.lock();
    assert_eq!(
        prompts.len(),
        1,
        "all parked prompts share one resumed turn"
    );
    assert!(prompts[0].contains("First queued check\n\nSecond queued check"));
    assert!(!backend.agent.has_queued(session_id));
    assert!(backend.boss.document().outbox.is_empty());
    assert_eq!(
        supervisor_capture.prompts.lock().len(),
        notices_after_finish,
        "resumption adds no notice; finish reports are still allowed"
    );
    drop(prompts);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// Two summons under one `groupId` make a wave: membership is
/// durable, every member's terminal state tallies once, and the
/// supervisor gets a single resolution notice whose outbox entry
/// dedupes re-delivery and survives reopening the document.
#[test]
fn a_wave_reports_once_when_every_member_settles() {
    use waku_protocol::boss::BossOperation;
    let root = std::env::temp_dir().join(format!("summon-wave-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    let (held_task, held) = hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");

    let summon = |job: &str| {
        let mut op = summon_op(&backend, &root, job, ProviderKind::Codex, Some("gpt-5.5"));
        if let BossOperation::Summon { group_id, .. } = &mut op {
            *group_id = Some("wave-1".into());
        }
        let waku_protocol::boss::BossResult::Summoned { session_id, .. } = backend
            .handle_boss_operation(Some(boss), op, &EventSink::detached())
            .unwrap()
        else {
            panic!("expected a summoned result")
        };
        session_id
    };
    let first = summon("alpha");
    let second = summon("beta");
    let wave = backend
        .boss
        .document()
        .waves
        .iter()
        .find(|wave| wave.id == "wave-1")
        .expect("the group id opened a wave")
        .clone();
    assert_eq!(wave.supervisor_id, boss);
    assert_eq!(
        wave.members
            .iter()
            .map(|member| member.session_id)
            .collect::<Vec<_>>(),
        vec![first, second]
    );
    assert!(wave.resolved_at.is_none());

    // A capture driver counts what reaches the supervisor, then the
    // held slot frees: each member's launch dies on the fixture's
    // missing binary and expires as failed.
    let capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        boss,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(capture.clone()),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.to_path_buf(),
        },
    );
    backend
        .resource_broker()
        .unwrap()
        .release_admission(held_task, held);
    backend.run_summon_scheduler();
    for member in [first, second] {
        assert!(backend.boss.employee(member).unwrap().expired());
    }

    let document = backend.boss.document();
    let wave = document
        .waves
        .iter()
        .find(|wave| wave.id == "wave-1")
        .unwrap();
    assert!(wave.resolved_at.is_some());
    assert_eq!(document.wave_outbox.len(), 1, "one resolution, one notice");
    let wave_prompts: Vec<String> = capture
        .prompts
        .lock()
        .iter()
        .filter(|prompt| prompt.contains("Wave \"wave-1\""))
        .cloned()
        .collect();
    assert_eq!(wave_prompts.len(), 1, "{wave_prompts:?}");
    assert!(wave_prompts[0].contains("0 finished, 2 blocked/failed"));
    assert!(backend.boss.wave_outbox_pending().is_empty());
    // Re-driving the outbox cannot repeat the parked notice.
    backend.deliver_wave_notifications();
    assert_eq!(
        capture
            .prompts
            .lock()
            .iter()
            .filter(|prompt| prompt.contains("Wave \"wave-1\""))
            .count(),
        1
    );
    // The resolution survives reopening the Boss document.
    let reopened = crate::boss::BossService::open(root.join("boss")).unwrap();
    let reopened_document = reopened.document();
    let wave = reopened_document
        .waves
        .iter()
        .find(|wave| wave.id == "wave-1")
        .unwrap();
    assert!(wave.resolved_at.is_some());
    assert_eq!(reopened_document.wave_outbox.len(), 1);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// Cancelling every member resolves the wave too — the notice reads
/// as cancelled, not a clean finish.
#[test]
fn an_all_cancelled_wave_reports_as_cancelled() {
    use waku_protocol::boss::{BossOperation, EmployeeControl};
    let root = std::env::temp_dir().join(format!("summon-wave-stop-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");

    let summon = |job: &str| {
        let mut op = summon_op(&backend, &root, job, ProviderKind::Codex, Some("gpt-5.5"));
        if let BossOperation::Summon { group_id, .. } = &mut op {
            *group_id = Some("wave-stop".into());
        }
        let waku_protocol::boss::BossResult::Summoned { session_id, .. } = backend
            .handle_boss_operation(Some(boss), op, &EventSink::detached())
            .unwrap()
        else {
            panic!("expected a summoned result")
        };
        session_id
    };
    let first = summon("alpha");
    let second = summon("beta");
    let capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        boss,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(capture.clone()),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.to_path_buf(),
        },
    );
    for member in [first, second] {
        backend
            .handle_boss_operation(
                Some(boss),
                BossOperation::Control {
                    session_id: member,
                    action: EmployeeControl::Stop,
                },
                &EventSink::detached(),
            )
            .unwrap();
    }
    let prompts = capture.prompts.lock().clone();
    let wave_prompts: Vec<&String> = prompts
        .iter()
        .filter(|prompt| prompt.contains("Wave \"wave-stop\""))
        .collect();
    assert_eq!(wave_prompts.len(), 1, "{wave_prompts:?}");
    assert!(wave_prompts[0].contains("all 2 members were cancelled"));
    assert!(
        backend
            .boss
            .document()
            .waves
            .iter()
            .find(|wave| wave.id == "wave-stop")
            .unwrap()
            .resolved_at
            .is_some()
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// `control`'s `setWorkspace` action is the boss-side move a client
/// drives with separate stop/switch/resume steps: the session rebinds
/// to a fresh daemon worktree, the employee record stays live, and the
/// next delivered prompt carries the move notice. A rejected switch —
/// the local target it already occupies, or a base ref Git cannot
/// resolve — leaves the employee bound to its old workspace with its
/// runtime untouched.
#[test]
fn boss_set_workspace_moves_an_employee_between_workspaces() {
    use waku_protocol::boss::{BossOperation, EmployeeControl};
    let root = std::env::temp_dir().join(format!("boss-set-workspace-{}", Uuid::new_v4()));
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let git = |args: &[&str]| {
        let output = crate::command_env::search_path_command("git")
            .args(args)
            .current_dir(&project)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "--quiet", "-b", "main"]);
    git(&["config", "core.autocrlf", "false"]);
    std::fs::write(project.join("README.md"), "main\n").unwrap();
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Goddard Tests",
        "-c",
        "user.email=waku@example.com",
        "commit",
        "--quiet",
        "-m",
        "initial",
    ]);

    let (backend, supervisor) = surface_test_backend(&root);
    let backend = Arc::new(backend);
    backend.boss.set_session_id(supervisor).unwrap();
    let persona = backend.boss.document().personas[0].id;
    let employee = backend
        .boss
        .prepare_employee(
            supervisor,
            Some(persona),
            "Move job".into(),
            None,
            false,
            waku_protocol::boss::EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    let employee_id = employee.session_id;
    backend.boss.add_employee(employee).unwrap();
    let git_project = Project::from_path(dunce::canonicalize(&project).unwrap());
    let mut child = AgentSession::new(git_project.id, ProviderKind::Codex);
    child.id = employee_id;
    child.boss_managed = true;
    child.begin_turn("Continue the assigned job");
    child.status = SessionStatus::Working;
    {
        let mut state = backend.task_state.lock();
        state.projects.push(git_project);
        state.push_session(child);
        backend.task_store.save(&mut state).unwrap();
    }
    let mut daemon_settings = backend.settings.get();
    daemon_settings.provider_binary_overrides.insert(
        ProviderKind::Codex,
        root.join("missing-codex").display().to_string(),
    );
    backend.settings.replace(daemon_settings).unwrap();
    let first_capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        employee_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(first_capture.clone()),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: project.clone(),
        },
    );
    let transitions = Arc::new(Mutex::new(Vec::new()));
    let snapshots = transitions.clone();
    let weak_backend = Arc::downgrade(&backend);
    backend.boss.set_task_notifier(Arc::new(move || {
        let backend = weak_backend.upgrade().unwrap();
        let employee = backend.boss.employee(employee_id).unwrap();
        let status = backend
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|session| session.id == employee_id)
            .unwrap()
            .status;
        let has_runtime = backend.sessions.lock().contains_key(&employee_id);
        snapshots.lock().push((
            employee.workspace_transition,
            employee.expired(),
            status,
            has_runtime,
        ));
    }));
    let switch = |workspace: AgentWorkspace, base_branch: Option<&str>| {
        backend.handle_boss_operation(
            Some(supervisor),
            BossOperation::Control {
                session_id: employee_id,
                action: EmployeeControl::SetWorkspace {
                    workspace,
                    base_branch: base_branch.map(str::to_owned),
                },
            },
            &EventSink::detached(),
        )
    };

    // Rejected switches never touch the running employee.
    assert!(switch(AgentWorkspace::Local, None).is_err());
    assert!(switch(AgentWorkspace::Worktree, Some("no-such-ref")).is_err());
    assert!(switch(AgentWorkspace::Worktree, None).is_err());
    {
        let state = backend.task_state.lock();
        let session = state
            .sessions
            .iter()
            .find(|session| session.id == employee_id)
            .unwrap();
        assert!(session.workspace.is_local());
    }
    assert_eq!(*first_capture.shutdowns.lock(), 0);
    assert!(!backend.boss.employee(employee_id).unwrap().expired());

    // The switch itself lands; only the resume prompt's provider
    // launch fails under the test's missing binary.
    let error = switch(AgentWorkspace::Worktree, Some("main")).unwrap_err();
    assert!(
        format!("{error:#}").contains("could not be resumed"),
        "{error:#}"
    );
    let worktree_path = {
        let state = backend.task_state.lock();
        let session = state
            .sessions
            .iter()
            .find(|session| session.id == employee_id)
            .unwrap();
        let SessionWorkspace::Worktree {
            path, base_branch, ..
        } = &session.workspace
        else {
            panic!("expected a worktree workspace")
        };
        assert_eq!(base_branch.as_deref(), Some("main"));
        let repository = dunce::canonicalize(&project).unwrap();
        assert!(path.starts_with(repository.parent().unwrap().join("worktrees")));
        assert!(crate::worktree::is_linked_worktree(path));
        let context = session
            .pending_provider_context
            .as_ref()
            .unwrap()
            .replace('\\', "/");
        let slashed = |p: &Path| p.display().to_string().replace('\\', "/");
        assert!(context.contains(&slashed(&path)));
        let project = dunce::canonicalize(&project).unwrap_or(project);
        assert!(context.contains(&slashed(&project)));
        path.clone()
    };
    // The old runtime was retired, the record is live again, and the
    // resume prompt waits parked for the next runtime.
    assert_eq!(*first_capture.shutdowns.lock(), 1);
    assert!(!backend.boss.employee(employee_id).unwrap().expired());
    assert!(backend.agent.has_queued(employee_id));
    assert!(
        !backend
            .boss
            .employee(employee_id)
            .unwrap()
            .workspace_transition
    );
    let published = transitions.lock();
    assert!(published.iter().any(
        |&(transitioning, expired, status, has_runtime)| transitioning
            && !expired
            && status == SessionStatus::Working
            && has_runtime
    ));
    assert!(published.iter().all(|&(_, expired, _, _)| !expired));
    drop(published);

    // Once a runtime exists the parked resume delivers with the move
    // notice folded into it.
    let second_capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        employee_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(second_capture.clone()),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: worktree_path.clone(),
        },
    );
    backend
        .queue_agent_prompt_hidden(
            employee_id,
            "check in".into(),
            Some(supervisor),
            &EventSink::detached(),
        )
        .unwrap();
    {
        let prompts = second_capture.prompts.lock();
        assert_eq!(prompts.len(), 2, "{prompts:?}");
        assert!(prompts[0].contains(&worktree_path.display().to_string()));
        assert!(prompts[0].contains("Continue the job"));
    }

    // Switching back rebinds the session to the primary checkout.
    assert!(switch(AgentWorkspace::Local, None).is_err());
    {
        let state = backend.task_state.lock();
        let session = state
            .sessions
            .iter()
            .find(|session| session.id == employee_id)
            .unwrap();
        assert!(session.workspace.is_local());
    }
    assert_eq!(*second_capture.shutdowns.lock(), 1);
    assert!(!backend.boss.employee(employee_id).unwrap().expired());

    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// `merge submit` is per-project opt-in: a worktree employee whose
/// project never enabled submissions is refused outright, an employee
/// credential cannot flip the switch itself, and the boss's
/// `setProjectSubmissions` lets the same submission land on the QA
/// branch. The flag is stored on the project row — it survives a
/// reload.
#[test]
fn merge_submit_requires_per_project_opt_in() {
    use waku_protocol::boss::BossOperation;
    let root = std::env::temp_dir().join(format!("waku-merge-gate-{}", Uuid::new_v4()));
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let git = |cwd: &Path, args: &[&str]| {
        let output = crate::command_env::search_path_command("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    git(&project, &["init", "--quiet", "-b", "main"]);
    git(&project, &["config", "core.autocrlf", "false"]);
    git(&project, &["config", "user.name", "Goddard Tests"]);
    git(&project, &["config", "user.email", "waku@example.com"]);
    git(
        &project,
        &[
            "remote",
            "add",
            "origin",
            "git@github.com:example/project.git",
        ],
    );
    std::fs::write(project.join("README.md"), "main\n").unwrap();
    git(&project, &["add", "."]);
    git(
        &project,
        &[
            "-c",
            "user.name=Goddard Tests",
            "-c",
            "user.email=waku@example.com",
            "commit",
            "--quiet",
            "-m",
            "initial",
        ],
    );
    git(&project, &["branch", "dev"]);
    let dev = root.join("dev");
    git(&project, &["worktree", "add", dev.to_str().unwrap(), "dev"]);
    let employee_worktree = root.join("employee");
    git(
        &project,
        &[
            "worktree",
            "add",
            "--detach",
            employee_worktree.to_str().unwrap(),
            "main",
        ],
    );
    std::fs::write(employee_worktree.join("unit.txt"), "unit\n").unwrap();
    git(&employee_worktree, &["add", "."]);
    git(
        &employee_worktree,
        &[
            "-c",
            "user.name=Goddard Tests",
            "-c",
            "user.email=waku@example.com",
            "commit",
            "--quiet",
            "-m",
            "feat: unit",
        ],
    );

    let original_sha = git(&employee_worktree, &["rev-parse", "HEAD"]);
    std::fs::write(dev.join("README.md"), "advance QA directly\n").unwrap();
    git(&dev, &["commit", "-qam", "advance QA without merge submit"]);

    let (backend, supervisor) = surface_test_backend(&root);
    backend.boss.set_session_id(supervisor).unwrap();
    let git_project = Project::from_path(dunce::canonicalize(&project).unwrap());
    assert!(!git_project.submissions_enabled);
    let employee_id = Uuid::new_v4();
    let mut child = AgentSession::new(git_project.id, ProviderKind::Codex);
    child.id = employee_id;
    child.boss_managed = true;
    child.workspace = SessionWorkspace::Worktree {
        path: employee_worktree.clone(),
        name: "employee".into(),
        branch: None,
        base_branch: Some("main".into()),
        adopted_by: None,
        borrowed: false,
    };
    child.begin_turn("Submit the unit to QA");
    {
        let mut state = backend.task_state.lock();
        state.projects.push(git_project);
        state.push_session(child);
        backend.task_store.save(&mut state).unwrap();
    }

    // Off by default — the refusal fires before Git is touched.
    let error = backend.agent_merge_submit(Some(employee_id)).unwrap_err();
    assert!(
        format!("{error:#}").contains("submissions not enabled for this project"),
        "{error:#}"
    );

    assert!(matches!(
        backend.list_submitted_commits().unwrap(),
        ResponsePayload::SubmittedCommits { commits } if commits.is_empty()
    ));

    // An employee credential cannot opt its own project in, and an
    // unknown reference fails instead of materializing state.
    assert!(
        backend
            .handle_boss_operation(
                Some(employee_id),
                BossOperation::SetProjectSubmissions {
                    project: "project".into(),
                    enabled: true,
                },
                &EventSink::detached(),
            )
            .is_err()
    );
    assert!(
        backend
            .handle_boss_operation(
                Some(supervisor),
                BossOperation::SetProjectSubmissions {
                    project: "no-such-project".into(),
                    enabled: true,
                },
                &EventSink::detached(),
            )
            .is_err()
    );

    // The boss opts the project in by name; the same submit lands.
    backend
        .handle_boss_operation(
            Some(supervisor),
            BossOperation::SetProjectSubmissions {
                project: "project".into(),
                enabled: true,
            },
            &EventSink::detached(),
        )
        .unwrap();
    let ResponsePayload::AgentMergeSubmitted { sha, .. } =
        backend.agent_merge_submit(Some(employee_id)).unwrap()
    else {
        panic!("expected a landed sha")
    };
    assert_eq!(
        git(&dev, &["rev-parse", "--verify", "HEAD"]).trim(),
        sha,
        "the QA worktree fast-forwarded to the landed unit"
    );
    assert!(dev.join("unit.txt").exists());
    assert_ne!(original_sha.trim(), sha);
    let stored = backend.task_store.load().unwrap();
    let child = stored
        .sessions
        .iter()
        .find(|child| child.id == employee_id)
        .unwrap();
    assert!(
        child.last_work_landed(),
        "the catalog retains the landing on reload"
    );
    {
        let mut state = backend.task_state.lock();
        let child = state.session_mut(employee_id).unwrap();
        child.finish_active_turn(TurnStatus::Completed);
        assert!(child.list_projection().last_work_landed());
        child.begin_turn("Continue with new work");
        assert!(!child.last_work_landed());
    }
    backend.agent_merge_submit(Some(employee_id)).unwrap();
    assert!(
        !backend
            .task_state
            .lock()
            .session_mut(employee_id)
            .unwrap()
            .last_work_landed(),
        "a no-op submit does not supersede new work"
    );
    let submitted_commits = || match backend.list_submitted_commits().unwrap() {
        ResponsePayload::SubmittedCommits { commits } => commits,
        other => panic!("expected submitted commits, got {other:?}"),
    };
    let commits = submitted_commits();
    let [commit] = commits.as_slice() else {
        panic!("only the employee landing belongs in the feed, got {commits:?}");
    };
    assert_eq!(commit.sha, sha);
    assert_eq!(commit.task_id, Some(employee_id));
    assert_eq!(commit.workspace, dunce::canonicalize(&project).unwrap());
    assert_eq!(commit.subject, "feat: unit");
    assert_eq!((commit.additions, commit.deletions), (1, 0));
    assert_eq!(
        commit.web_url,
        Some(format!("https://github.com/example/project/commit/{sha}"))
    );
    assert!(
        commit
            .submitted_at
            .abs_diff(waku_protocol::model::unix_time())
            < 60
    );

    // An unavailable task removes the link while leaving the receipt visible.
    backend
        .task_state
        .lock()
        .sessions
        .retain(|session| session.id != employee_id);
    assert_eq!(submitted_commits()[0].task_id, None);

    let connection = rusqlite::Connection::open(backend.task_store.path()).unwrap();
    let old = waku_protocol::model::unix_time() - (30 * 24 * 60 * 60 + 5);
    connection
        .execute(
            "UPDATE submitted_commits SET submitted_at = ?1 WHERE sha = ?2",
            rusqlite::params![old, sha],
        )
        .unwrap();
    assert!(submitted_commits().is_empty());

    // The flag lives on the project row, not in memory.
    let restored = backend.task_store.load().unwrap();
    assert!(
        restored
            .projects
            .iter()
            .find(|project| project.name == "project")
            .unwrap()
            .submissions_enabled
    );

    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// A client `SaveTaskState` echoes each project as a `Project` literal —
/// daemon-owned fields arrive as defaults and must not overwrite the
/// submissions opt-in, the QA-branch override, or the legacy friend
/// marker a boss op or friend delivery wrote on the row.
#[test]
fn client_state_save_preserves_daemon_project_fields() {
    use waku_protocol::boss::BossOperation;
    let root = std::env::temp_dir().join(format!("waku-project-merge-{}", Uuid::new_v4()));
    let project_dir = root.join("project");
    std::fs::create_dir_all(&project_dir).unwrap();

    let (backend, supervisor) = surface_test_backend(&root);
    backend.boss.set_session_id(supervisor).unwrap();
    let project = Project::from_path(dunce::canonicalize(&project_dir).unwrap());
    let project_id = project.id;
    {
        let mut state = backend.task_state.lock();
        state.projects.push(project.clone());
        state
            .projects
            .iter_mut()
            .find(|row| row.id == project_id)
            .unwrap()
            .friend_peer_id = Some("peer".into());
        backend.task_store.save(&mut state).unwrap();
    }

    // The boss opts the project in and overrides its QA branch.
    backend
        .handle_boss_operation(
            Some(supervisor),
            BossOperation::SetProjectSubmissions {
                project: "project".into(),
                enabled: true,
            },
            &EventSink::detached(),
        )
        .unwrap();
    backend
        .handle_boss_operation(
            Some(supervisor),
            BossOperation::SetProjectQaBranch {
                project: "project".into(),
                branch: Some("release".into()),
            },
            &EventSink::detached(),
        )
        .unwrap();

    // The client's save echoes the row with its own edit — a star —
    // and defaults for every field it does not own.
    let mut echoed = project.clone();
    echoed.starred = true;
    backend
        .handle(
            waku_protocol::Request {
                request_id: Uuid::new_v4(),
                session_id: Uuid::nil(),
                runtime_id: Uuid::nil(),
                command: Command::SaveTaskState {
                    projects: vec![echoed],
                    live_session_ids: Vec::new(),
                    sessions: Vec::new(),
                    session_tails: Vec::new(),
                },
            },
            EventSink::detached(),
            None,
        )
        .unwrap();

    let state = backend.task_state.lock();
    let row = state
        .projects
        .iter()
        .find(|project| project.id == project_id)
        .unwrap();
    assert!(
        row.submissions_enabled,
        "a client save must not revert the submissions opt-in"
    );
    assert_eq!(row.qa_branch.as_deref(), Some("release"));
    assert_eq!(row.friend_peer_id.as_deref(), Some("peer"));
    assert!(row.starred, "client-owned edits still apply");

    drop(state);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// A boss `project` reference resolves through the same ownership rule
/// `project_for_path` applies — a path beneath the registered root
/// names the project — and a same-named temporary row never shadows
/// the registered one.
#[test]
fn registered_project_reference_covers_descendants_and_skips_temporaries() {
    use waku_protocol::boss::BossOperation;
    let root = std::env::temp_dir().join(format!("waku-project-ref-{}", Uuid::new_v4()));
    let project_dir = root.join("project");
    let nested = project_dir.join("nested");
    std::fs::create_dir_all(&nested).unwrap();

    let (backend, supervisor) = surface_test_backend(&root);
    backend.boss.set_session_id(supervisor).unwrap();
    // A temporary ad-hoc project shares the basename and sorts first.
    let mut temporary = Project::from_path(root.join("elsewhere"));
    temporary.name = "project".into();
    temporary.temporary = true;
    let project = Project::from_path(dunce::canonicalize(&project_dir).unwrap());
    let project_id = project.id;
    {
        let mut state = backend.task_state.lock();
        state.projects.push(temporary);
        state.projects.push(project);
        backend.task_store.save(&mut state).unwrap();
    }

    // The name resolves the registered row, not the temporary.
    backend
        .handle_boss_operation(
            Some(supervisor),
            BossOperation::SetProjectSubmissions {
                project: "project".into(),
                enabled: true,
            },
            &EventSink::detached(),
        )
        .unwrap();
    // A path beneath the registered root names the project too.
    backend
        .handle_boss_operation(
            Some(supervisor),
            BossOperation::SetProjectQaBranch {
                project: nested.to_string_lossy().into_owned(),
                branch: Some("release".into()),
            },
            &EventSink::detached(),
        )
        .unwrap();

    let state = backend.task_state.lock();
    let row = state
        .projects
        .iter()
        .find(|project| project.id == project_id)
        .unwrap();
    assert!(row.submissions_enabled);
    assert_eq!(row.qa_branch.as_deref(), Some("release"));

    drop(state);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// `setProjectQaBranch` retargets a project's review train: the
/// override lands `merge submit` units on it, `project_qa_branch`
/// resolves it for the project's checkout and its linked worktrees,
/// and clearing the override re-inherits the daemon-global setting.
/// Backups use that same landing SHA and the confirmed push destination.
/// An unusable branch name is rejected at the op, not at submit time.
#[test]
fn merge_submit_honors_per_project_qa_branch_and_backup() {
    use waku_protocol::boss::BossOperation;
    use waku_protocol::landing::{MergeSubmitBackupOutcome, MergeSubmitBackupTarget};
    let root = std::env::temp_dir().join(format!("waku-qa-branch-{}", Uuid::new_v4()));
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let git = |cwd: &Path, args: &[&str]| {
        let output = crate::command_env::search_path_command("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    git(&project, &["init", "--quiet", "-b", "main"]);
    git(&project, &["config", "core.autocrlf", "false"]);
    git(&project, &["config", "user.name", "Goddard Tests"]);
    git(&project, &["config", "user.email", "waku@example.com"]);
    std::fs::write(project.join("README.md"), "main\n").unwrap();
    git(&project, &["add", "."]);
    git(
        &project,
        &[
            "-c",
            "user.name=Goddard Tests",
            "-c",
            "user.email=waku@example.com",
            "commit",
            "--quiet",
            "-m",
            "initial",
        ],
    );
    git(&project, &["branch", "dev"]);
    git(&project, &["branch", "release"]);
    let dev = root.join("dev");
    let release = root.join("release");
    git(&project, &["worktree", "add", dev.to_str().unwrap(), "dev"]);
    git(
        &project,
        &["worktree", "add", release.to_str().unwrap(), "release"],
    );
    let employee_worktree = root.join("employee");
    git(
        &project,
        &[
            "worktree",
            "add",
            "--detach",
            employee_worktree.to_str().unwrap(),
            "main",
        ],
    );
    let commit_unit = |file: &str| {
        std::fs::write(employee_worktree.join(file), "unit\n").unwrap();
        git(&employee_worktree, &["add", "."]);
        git(
            &employee_worktree,
            &[
                "-c",
                "user.name=Goddard Tests",
                "-c",
                "user.email=waku@example.com",
                "commit",
                "--quiet",
                "-m",
                "feat: unit",
            ],
        );
    };
    commit_unit("unit-a.txt");

    let (backend, supervisor) = surface_test_backend(&root);
    backend.boss.set_session_id(supervisor).unwrap();
    let git_project = Project::from_path(dunce::canonicalize(&project).unwrap());
    let project_id = git_project.id;
    let employee_id = Uuid::new_v4();
    let mut child = AgentSession::new(project_id, ProviderKind::Codex);
    child.id = employee_id;
    child.boss_managed = true;
    child.workspace = SessionWorkspace::Worktree {
        path: employee_worktree.clone(),
        name: "employee".into(),
        branch: None,
        base_branch: Some("main".into()),
        adopted_by: None,
        borrowed: false,
    };
    {
        let mut state = backend.task_state.lock();
        let mut git_project = git_project;
        git_project.submissions_enabled = true;
        state.projects.push(git_project);
        state.push_session(child);
        backend.task_store.save(&mut state).unwrap();
    }

    // Without an override the global setting decides: `dev`.
    let canonical_project = dunce::canonicalize(&project).unwrap();
    assert_eq!(backend.project_qa_branch(&canonical_project), "dev");
    assert_eq!(
        backend.project_qa_branch(&dunce::canonicalize(&employee_worktree).unwrap()),
        "dev",
        "a linked worktree resolves to its project's override"
    );

    // Garbage names fail the op instead of breaking a later submit.
    assert!(
        backend
            .handle_boss_operation(
                Some(supervisor),
                BossOperation::SetProjectQaBranch {
                    project: "project".into(),
                    branch: Some("-x".into()),
                },
                &EventSink::detached(),
            )
            .is_err()
    );

    backend
        .handle_boss_operation(
            Some(supervisor),
            BossOperation::SetProjectQaBranch {
                project: "project".into(),
                branch: Some(" release ".into()),
            },
            &EventSink::detached(),
        )
        .unwrap();
    assert_eq!(backend.project_qa_branch(&canonical_project), "release");
    assert_eq!(
        backend.project_qa_branch(&dunce::canonicalize(&employee_worktree).unwrap()),
        "release"
    );
    // Other repositories keep the global default.
    assert_eq!(
        backend.project_qa_branch(Path::new("/tmp")),
        backend.settings.get().qa_branch
    );

    let remote = root.join("backup.git");
    let decoy = root.join("unconfirmed.git");
    for path in [&remote, &decoy] {
        git(
            &root,
            &["init", "--quiet", "--bare", path.to_str().unwrap()],
        );
    }
    git(
        &project,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    // Even a mirror remote may only publish the one confirmed ref.
    git(&project, &["config", "remote.origin.mirror", "true"]);
    let request = |agent: Option<Uuid>, command| {
        backend.handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id: agent.unwrap_or(Uuid::nil()),
                runtime_id: Uuid::nil(),
                command,
            },
            EventSink::detached(),
            agent,
        )
    };
    let inspect = || {
        let ResponsePayload::MergeSubmitBackupProject { project } =
            request(None, Command::InspectMergeSubmitBackup { project_id }).unwrap()
        else {
            panic!("expected backup configuration")
        };
        project
    };
    let info = inspect();
    assert_eq!(info.qa_branch, "release");
    let backup_ref = "refs/heads/backup/release";
    let configure = Command::ConfigureMergeSubmitBackup {
        project_id,
        target: Some(MergeSubmitBackupTarget {
            qa_branch: info.qa_branch,
            remote: info.remotes[0].clone(),
            branch: "backup/release".into(),
        }),
    };
    assert!(request(Some(employee_id), configure.clone()).is_err());
    request(None, configure).unwrap();
    assert!(git(&remote, &["for-each-ref"]).is_empty());

    std::fs::write(release.join("local.txt"), "local\n").unwrap();
    git(&release, &["add", "local.txt"]);
    git(
        &release,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=waku@example.com",
            "commit",
            "--quiet",
            "-m",
            "earlier local work",
        ],
    );
    let ResponsePayload::AgentMergeSubmitted { sha, backup, .. } =
        request(Some(employee_id), Command::AgentMergeSubmit).unwrap()
    else {
        panic!("expected a landed sha")
    };
    assert!(matches!(
        backup,
        Some(MergeSubmitBackupOutcome::Pushed { .. })
    ));
    assert_eq!(
        git(&remote, &["for-each-ref", "--format=%(refname)"]).trim(),
        backup_ref
    );
    assert_eq!(git(&remote, &["rev-parse", backup_ref]).trim(), sha);
    assert_eq!(
        git(&remote, &["show", "backup/release:local.txt"]),
        "local\n"
    );
    assert_eq!(
        git(&release, &["rev-parse", "--verify", "HEAD"]).trim(),
        sha,
        "the submission landed on the per-project QA branch"
    );
    assert!(release.join("unit-a.txt").exists());
    assert!(!dev.join("unit-a.txt").exists(), "dev was not advanced");

    git(
        &project,
        &["remote", "set-url", "origin", decoy.to_str().unwrap()],
    );
    commit_unit("unit-b.txt");
    let ResponsePayload::AgentMergeSubmitted {
        sha: new_sha,
        backup,
        ..
    } = request(Some(employee_id), Command::AgentMergeSubmit).unwrap()
    else {
        panic!("the local landing should succeed when the backup fails")
    };
    assert!(matches!(
        backup,
        Some(MergeSubmitBackupOutcome::Failed { .. })
    ));
    assert!(git(&decoy, &["for-each-ref"]).is_empty());
    assert_eq!(git(&remote, &["rev-parse", backup_ref]).trim(), sha);
    assert_eq!(git(&release, &["rev-parse", "HEAD"]).trim(), new_sha);
    let state = inspect().state.unwrap();
    assert_eq!(state.last_backed_up.as_deref(), Some(sha.as_str()));
    assert_eq!(state.pending.unwrap().sha, new_sha);

    git(
        &project,
        &["remote", "set-url", "origin", remote.to_str().unwrap()],
    );
    let retry = Command::RetryMergeSubmitBackup { project_id };
    assert!(request(Some(employee_id), retry.clone()).is_err());
    assert!(matches!(
        request(None, retry).unwrap(),
        ResponsePayload::MergeSubmitBackupRetried {
            sha,
            backup: MergeSubmitBackupOutcome::Pushed { .. },
        } if sha == new_sha
    ));
    assert_eq!(git(&remote, &["rev-parse", backup_ref]).trim(), new_sha);
    assert!(inspect().state.unwrap().pending.is_none());

    // Clearing the override re-inherits the global setting.
    backend
        .handle_boss_operation(
            Some(supervisor),
            BossOperation::SetProjectQaBranch {
                project: "project".into(),
                branch: None,
            },
            &EventSink::detached(),
        )
        .unwrap();
    assert_eq!(backend.project_qa_branch(&canonical_project), "dev");
    let restored = backend.task_store.load().unwrap();
    assert!(
        restored
            .projects
            .iter()
            .find(|project| project.id == project_id)
            .unwrap()
            .qa_branch
            .is_none(),
        "the cleared override stayed cleared across reload"
    );

    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// Scripts chain bound operations in one invocation, and non-boss
/// sessions are refused. Rhai variables do not survive the call.
#[test]
fn boss_script_batches_operations_with_fresh_scope_per_invocation() {
    use waku_protocol::boss::{BossOperation, BossResult};
    let root = std::env::temp_dir().join(format!("boss-eval-{}", Uuid::new_v4()));
    let (backend, _) = surface_test_backend(&root);
    let boss = backend.boss.document().identity.id;
    backend.boss.set_session_id(boss).unwrap();
    let eval = |script: &str| {
        backend.handle_boss_operation(
            None,
            BossOperation::Eval {
                script: script.into(),
            },
            &EventSink::detached(),
        )
    };
    let BossResult::Eval { value, .. } = eval("let count = 40; count + 2").unwrap() else {
        panic!("expected an eval result")
    };
    assert_eq!(value, serde_json::json!(42));
    assert!(
        eval("count + 1").is_err(),
        "script variables must not persist between calls"
    );
    // Bound functions run real boss operations — a file write lands in
    // the boss's files root, and `view()` returns the bounded state digest.
    let BossResult::Eval { value, .. } = eval(
        "writeFile(\"memory/eval-note.md\", \"durable fact\"); readFile(\"memory/eval-note.md\")",
    )
    .unwrap() else {
        panic!("expected an eval result")
    };
    assert_eq!(value["content"], serde_json::json!("durable fact"));
    assert_eq!(
        std::fs::read_to_string(root.join("boss/files/memory/eval-note.md")).unwrap(),
        "durable fact"
    );
    let BossResult::Eval { value, .. } = eval("view().counts.personas > 0").unwrap() else {
        panic!("expected an eval result")
    };
    assert_eq!(value, serde_json::json!(true));
    let BossResult::Eval { output, .. } = eval("print(\"ping\")").unwrap() else {
        panic!("expected an eval result")
    };
    assert!(output.contains("ping"));
    assert!(eval("loop { }").is_err());
    // Boss session identity does not make Rhai variables persistent.
    assert!(
        backend
            .handle_boss_operation(
                Some(boss),
                BossOperation::Eval {
                    script: "count".into(),
                },
                &EventSink::detached(),
            )
            .is_err()
    );
    backend.boss.set_session_id(Uuid::new_v4()).unwrap();
    assert!(eval("count").is_err());
    assert!(
        backend
            .handle_boss_operation(
                Some(Uuid::new_v4()),
                BossOperation::Eval { script: "1".into() },
                &EventSink::detached(),
            )
            .is_err()
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// `createPlan` builds a boss-attached managed session: the registry
/// record, the planning marker, the Boss project, and the seeded
/// transcript all land before the provider launch is attempted — so a
/// missing test binary fails the call but leaves the session, like a
/// failed summon.
#[test]
fn create_plan_opens_a_seeded_managed_planning_session() {
    use waku_protocol::boss::BossOperation;
    let root = std::env::temp_dir().join(format!("boss-plan-{}", Uuid::new_v4()));
    let (backend, _) = surface_test_backend(&root);
    let mut daemon_settings = backend.settings.get();
    daemon_settings.provider_binary_overrides.insert(
        ProviderKind::Codex,
        root.join("missing-codex").display().to_string(),
    );
    backend.settings.replace(daemon_settings).unwrap();
    let events = EventSink::detached();
    let create = |caller,
                  title: &str,
                  plan_file: &str,
                  prompt: &str,
                  provider: Option<ProviderKind>,
                  model: Option<&str>,
                  reasoning_effort: Option<&str>| {
        backend.handle_boss_operation(
            caller,
            BossOperation::CreatePlan {
                title: title.into(),
                plan_file: plan_file.into(),
                prompt: prompt.into(),
                provider,
                model: model.map(str::to_owned),
                reasoning_effort: reasoning_effort.map(str::to_owned),
            },
            &events,
        )
    };
    // Only a boss principal or a human may open a plan.
    assert!(
        create(
            Some(Uuid::new_v4()),
            "Auth",
            "auth.md",
            "plan it",
            None,
            None,
            None
        )
        .is_err()
    );
    // The launch fails on the missing binary; the session and its
    // registry record still landed.
    assert!(
        create(
            None,
            "Auth",
            "auth.md",
            "plan the auth migration",
            None,
            None,
            None
        )
        .is_err()
    );
    let plan = backend.boss.plan_for_file("plans/auth.md").unwrap();
    assert_eq!(plan.idea, "Auth");
    assert_eq!(plan.finalized_at, None);
    let session = {
        let mut state = backend.task_state.lock();
        let index = state
            .sessions
            .iter()
            .position(|session| session.id == plan.session_id)
            .unwrap();
        backend
            .task_store
            .hydrate(&mut state.sessions[index])
            .unwrap();
        state.sessions[index].clone()
    };
    assert!(session.boss_managed);
    assert!(session.is_planning());
    assert_eq!(session.title, "Auth");
    assert_eq!(session.project_id, backend.boss.document().identity.id);
    // An op that names no model lands on the planning pick — Codex's
    // sol model at medium effort — not the sending session's config.
    assert_eq!(session.provider, ProviderKind::Codex);
    assert_eq!(session.model.as_deref(), Some("gpt-6.1-sol"));
    assert_eq!(session.reasoning_effort.as_deref(), Some("medium"));
    let planning = session.planning.clone().unwrap();
    assert_eq!(planning.plan_file, "plans/auth.md");
    assert_eq!(planning.idea, "Auth");
    assert_eq!(planning.finalized_at, None);
    assert_eq!(planning.label.key, "boss.planning_label");
    let seed = &session.messages[0].content;
    assert!(seed.contains("plan the auth migration"));
    assert!(seed.contains("plans/auth.md"));
    assert!(
        seed.contains(
            &backend
                .boss
                .plan_document_path("auth.md")
                .unwrap()
                .display()
                .to_string()
        )
    );
    assert!(seed.contains("never through project-relative filesystem writes"));
    // A second plan on the same document is refused; a different idea
    // runs alongside it, and an explicit model/effort still wins.
    assert!(
        create(
            None,
            "Auth again",
            "memory/plans/auth.md",
            "dup",
            None,
            None,
            None
        )
        .is_err()
    );
    assert!(
        create(
            None,
            "Billing",
            "billing.md",
            "plan billing",
            Some(ProviderKind::Codex),
            Some("gpt-5.5"),
            Some("high")
        )
        .is_err()
    );
    let billing_plan = backend.boss.plan_for_file("plans/billing.md").unwrap();
    {
        let mut state = backend.task_state.lock();
        let index = state
            .sessions
            .iter()
            .position(|session| session.id == billing_plan.session_id)
            .unwrap();
        backend
            .task_store
            .hydrate(&mut state.sessions[index])
            .unwrap();
        let billing = &state.sessions[index];
        assert_eq!(billing.model.as_deref(), Some("gpt-5.5"));
        assert_eq!(billing.reasoning_effort.as_deref(), Some("high"));
    }
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// A human `finalizePlan` is its own approver — no card parks — and the
/// stamp lands on the registry record, the session marker, and the
/// document freeze, while the implementation handoff parks on the boss
/// chat's durable queue. After the grace sweep the session is archived
/// like any managed task and can no longer summon.
#[test]
fn finalize_plan_freezes_the_document_then_the_grace_sweep_archives() {
    use waku_protocol::boss::{BossOperation, BossResult};
    let root = std::env::temp_dir().join(format!("boss-plan-final-{}", Uuid::new_v4()));
    // The grace sweep reaches the backend through the weak callback
    // `start_automations` installs in production — bind it directly.
    let (backend, boss) = surface_test_backend(&root);
    let backend = Arc::new(backend);
    backend.bind_boss_finish_callback();
    backend.boss.set_session_id(boss).unwrap();
    let mut daemon_settings = backend.settings.get();
    daemon_settings.provider_binary_overrides.insert(
        ProviderKind::Codex,
        root.join("missing-codex").display().to_string(),
    );
    backend.settings.replace(daemon_settings).unwrap();
    let events = EventSink::detached();
    assert!(
        backend
            .handle_boss_operation(
                None,
                BossOperation::CreatePlan {
                    title: "Auth".into(),
                    plan_file: "auth.md".into(),
                    prompt: "plan the auth migration".into(),
                    provider: Some(ProviderKind::Codex),
                    model: None,
                    reasoning_effort: None,
                },
                &events,
            )
            .is_err()
    );
    let plan = backend.boss.plan_for_file("plans/auth.md").unwrap();
    let BossResult::PlanFinalized {
        session_id,
        plan_file,
        finalized_at,
    } = backend
        .handle_boss_operation(
            None,
            BossOperation::FinalizePlan {
                reviewed: Some(review_plan_fixture(&backend, "plans/auth.md")),
                plan_file: Some("memory/plans/auth.md".into()),
                items: None,
            },
            &events,
        )
        .unwrap()
    else {
        panic!("expected the finalized result")
    };
    assert_eq!(session_id, plan.session_id);
    assert_eq!(plan_file, "plans/auth.md");
    assert!(finalized_at > 0);
    assert!(
        backend
            .agent
            .parked_permission_request(plan.session_id)
            .is_none(),
        "human finalization must not park another approval request"
    );
    assert_eq!(
        backend
            .boss
            .plan_for_file("plans/auth.md")
            .unwrap()
            .finalized_at,
        Some(finalized_at)
    );
    {
        let state = backend.task_state.lock();
        let session = state
            .sessions
            .iter()
            .find(|session| session.id == plan.session_id)
            .unwrap();
        assert_eq!(
            session.planning.as_ref().unwrap().finalized_at,
            Some(finalized_at)
        );
        assert!(session.archived_at.is_none());
    }
    // The boss chat carries the handoff: a hidden daemon-owned prompt
    // naming the frozen document, mirrored into the session document so
    // a restart cannot drop it. The boss session has no live runtime
    // here, so delivery waits in the parked queue.
    {
        let mut state = backend.task_state.lock();
        let index = state
            .sessions
            .iter()
            .position(|session| session.id == boss)
            .unwrap();
        backend
            .task_store
            .hydrate(&mut state.sessions[index])
            .unwrap();
        let handoff = state.sessions[index]
            .queued_messages
            .iter()
            .find(|queued| queued.is_agent_owned() && queued.hidden)
            .expect("the boss chat holds the parked handoff");
        assert!(handoff.content.contains("finalized its design"));
        assert!(handoff.content.contains("plans/auth.md"));
        let trigger = handoff
            .report_trigger
            .as_ref()
            .expect("the handoff records its turn trigger");
        assert_eq!(trigger.kind, crate::model::ReportTriggerKind::PlanFinalized);
        assert_eq!(trigger.employee, plan.session_id);
        assert_eq!(trigger.employee_name, "Auth");
        assert_eq!(trigger.job_title, "plans/auth.md");
    }
    // The document is frozen and re-finalizing is refused.
    assert!(
        backend
            .boss
            .handle(
                None,
                BossOperation::WriteFile {
                    path: "plans/auth.md".into(),
                    content: "edit".into(),
                },
            )
            .is_err()
    );
    assert!(
        backend
            .handle_boss_operation(
                None,
                BossOperation::FinalizePlan {
                    reviewed: Some(review_plan_fixture(&backend, "plans/auth.md")),
                    plan_file: Some("auth.md".into()),
                    items: None,
                },
                &events,
            )
            .is_err()
    );
    // During grace the planning session can still summon an employee;
    // its reports route back to it.
    let persona = backend.boss.document().personas[0].id;
    let employee = backend
        .boss
        .prepare_employee(
            plan.session_id,
            Some(persona),
            "Follow-up".into(),
            None,
            false,
            waku_protocol::boss::EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    assert_eq!(backend.boss.report_target(&employee), Some(plan.session_id));
    // Pending reports to a planning supervisor must not hold task_state
    // while the Boss asks whether that supervisor is still active. Use a
    // nonblocking assertion so a regression fails instead of hanging.
    let weak_backend = Arc::downgrade(&backend);
    backend.boss.set_session_active(Arc::new(move |session_id| {
        let backend = weak_backend.upgrade().unwrap();
        assert!(backend.task_state.try_lock().is_some());
        backend.session_active(session_id)
    }));
    backend
        .agent
        .note_driver_event(employee.session_id, &DriverEvent::TurnStarted);
    {
        let mut state = backend.task_state.lock();
        let supervisor = state
            .sessions
            .iter_mut()
            .find(|session| session.id == plan.session_id)
            .unwrap();
        supervisor
            .queued_messages
            .push(crate::model::QueuedMessage::agent(
                "unfinished report",
                Some(employee.session_id),
            ));
    }
    backend.run_summon_scheduler();
    {
        let mut state = backend.task_state.lock();
        let supervisor = state
            .sessions
            .iter_mut()
            .find(|session| session.id == plan.session_id)
            .unwrap();
        assert_eq!(supervisor.queued_messages.len(), 1);
        supervisor.queued_messages.clear();
    }
    // Elapse the window and the sweep archives the session; afterwards
    // it is a plain archived managed task — no more summons, and a
    // report would escalate to the boss session instead.
    backend
        .boss
        .set_plan_finalized_at(plan.session_id, 1)
        .unwrap();
    assert_eq!(
        backend
            .boss
            .archive_graced_plans(crate::model::unix_time())
            .unwrap(),
        1
    );
    {
        let state = backend.task_state.lock();
        let session = state
            .sessions
            .iter()
            .find(|session| session.id == plan.session_id)
            .unwrap();
        assert!(session.archived_at.is_some());
    }
    assert!(
        backend
            .boss
            .prepare_employee(
                plan.session_id,
                Some(persona),
                "Follow-up".into(),
                None,
                false,
                waku_protocol::boss::EmployeeGoal::Errand,
                None
            )
            .is_err()
    );
    assert_eq!(backend.boss.report_target(&employee), Some(boss));
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// Finalizing a plan parks its handoff behind the open Boss turn like any
/// employee notification; the prompt lands once the turn settles.
#[test]
fn finalize_plan_steers_an_open_boss_turn() {
    use crate::model::{ReportTriggerBoundary, ReportTriggerKind};
    use waku_protocol::boss::{BossOperation, BossResult};
    let root = std::env::temp_dir().join(format!("boss-plan-final-steer-{}", Uuid::new_v4()));
    let (backend, boss) = surface_test_backend(&root);
    backend.boss.set_session_id(boss).unwrap();
    let capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        boss,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(capture.clone()),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.clone(),
        },
    );
    backend
        .agent
        .note_driver_event(boss, &DriverEvent::TurnStarted);
    let mut settings = backend.settings.get();
    settings.provider_binary_overrides.insert(
        ProviderKind::Codex,
        root.join("missing-codex").display().to_string(),
    );
    backend.settings.replace(settings).unwrap();
    let events = EventSink::detached();
    assert!(
        backend
            .handle_boss_operation(
                None,
                BossOperation::CreatePlan {
                    title: "Auth".into(),
                    plan_file: "auth.md".into(),
                    prompt: "plan the auth migration".into(),
                    provider: Some(ProviderKind::Codex),
                    model: None,
                    reasoning_effort: None,
                },
                &events,
            )
            .is_err()
    );
    let plan = backend.boss.plan_for_file("plans/auth.md").unwrap();
    assert!(matches!(
        backend
            .handle_boss_operation(
                None,
                BossOperation::FinalizePlan {
                    reviewed: Some(review_plan_fixture(&backend, "plans/auth.md")),
                    plan_file: Some("auth.md".into()),
                    items: None,
                },
                &events,
            )
            .unwrap(),
        BossResult::PlanFinalized { .. }
    ));

    // Human approval cuts into the open Boss turn without opening another.
    let steers = capture.steers.lock().clone();
    assert_eq!(steers.len(), 1);
    assert!(steers[0].contains("finalized its design"));
    assert!(steers[0].contains("plans/auth.md"));
    assert!(capture.prompts.lock().is_empty());
    assert!(!backend.agent.has_queued(boss));
    let pending = backend.agent.take_pending_steer(boss, &steers[0]).unwrap();
    let queued_id = pending.queued_id.unwrap();
    record_agent_steer(
        &backend.task_state,
        &backend.task_store,
        boss,
        &pending.prompt,
        pending.sender.unwrap(),
        pending.hidden,
        pending.report_trigger,
        pending.queued_id,
    );
    assert!(
        unmirror_agent_queued_prompt(&backend.task_state, &backend.task_store, boss, queued_id)
            .unwrap()
    );
    let mut state = backend.task_state.lock();
    let session = state
        .sessions
        .iter_mut()
        .find(|session| session.id == boss)
        .unwrap();
    backend.task_store.hydrate(session).unwrap();
    let report = session
        .messages
        .iter()
        .find(|message| message.report_trigger.is_some())
        .expect("the parked handoff delivers with its marker");
    let trigger = report.report_trigger.as_ref().unwrap();
    assert_eq!(trigger.kind, ReportTriggerKind::PlanFinalized);
    assert_eq!(trigger.boundary, ReportTriggerBoundary::Steer);
    assert_eq!(trigger.employee, plan.session_id);
    assert_eq!(trigger.event_id, queued_id);
    drop(state);
    let _ = std::fs::remove_dir_all(root);
}

/// Plan finalization is the human's call alone: a scoped caller — the
/// boss agent, the planning session itself, any other session — is
/// refused outright, parks no approval request, and leaves the plan a
/// draft. The user's own call still lands.
#[test]
fn plan_finalization_is_user_only() {
    use waku_protocol::boss::BossOperation;
    let root = std::env::temp_dir().join(format!("boss-plan-user-only-{}", Uuid::new_v4()));
    let (backend, boss) = surface_test_backend(&root);
    backend.boss.set_session_id(boss).unwrap();
    let mut settings = backend.settings.get();
    settings.provider_binary_overrides.insert(
        ProviderKind::Codex,
        root.join("missing-codex").display().to_string(),
    );
    backend.settings.replace(settings).unwrap();
    let events = EventSink::detached();
    assert!(
        backend
            .handle_boss_operation(
                None,
                BossOperation::CreatePlan {
                    title: "Auth".into(),
                    plan_file: "auth.md".into(),
                    prompt: "plan auth".into(),
                    provider: Some(ProviderKind::Codex),
                    model: None,
                    reasoning_effort: None,
                },
                &events,
            )
            .is_err()
    );
    let planning = backend
        .boss
        .plan_for_file("plans/auth.md")
        .unwrap()
        .session_id;
    for caller in [boss, planning, Uuid::new_v4()] {
        for plan_file in [None, Some("plans/auth.md".into())] {
            let error = backend
                .handle_boss_operation(
                    Some(caller),
                    BossOperation::FinalizePlan {
                        reviewed: Some(review_plan_fixture(&backend, "plans/auth.md")),
                        plan_file,
                        items: None,
                    },
                    &events,
                )
                .expect_err("an agent can neither finalize nor request finalization");
            assert!(error.to_string().contains("user-only"), "{error:#}");
            assert!(backend.agent.parked_permission_request(boss).is_none());
            assert!(backend.agent.parked_permission_request(planning).is_none());
            assert!(backend.boss.plan(planning).unwrap().finalized_at.is_none());
        }
    }
    // The user's own call still approves and freezes the document.
    backend
        .handle_boss_operation(
            None,
            BossOperation::FinalizePlan {
                reviewed: Some(review_plan_fixture(&backend, "plans/auth.md")),
                plan_file: Some("plans/auth.md".into()),
                items: None,
            },
            &events,
        )
        .unwrap();
    let plan = backend.boss.plan(planning).unwrap();
    assert!(plan.finalized_at.is_some());
    assert_eq!(
        plan.outcome,
        Some(waku_protocol::boss::PlanOutcome::Approved)
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// The planning marker is daemon-owned: a stale client save can neither
/// unfinalize a frozen plan nor drop the marker, while a marker the
/// daemon copy lacks is adopted.
#[test]
fn a_stale_client_save_cannot_unfreeze_a_planning_session() {
    use waku_protocol::model::SessionPlanning;
    let marker = |finalized_at: Option<u64>| {
        Some(SessionPlanning {
            plan_file: "plans/auth.md".into(),
            idea: "Auth".into(),
            label: waku_protocol::WireTranslation::new("boss.planning_label", []),
            finalized_at,
        })
    };
    let mut existing = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    existing.planning = marker(Some(10));
    let mut incoming = existing.clone();
    incoming.planning.as_mut().unwrap().finalized_at = None;
    incoming.updated_at = existing.updated_at + 1;
    merge_stale_session_metadata(&mut existing, incoming);
    assert_eq!(existing.planning.as_ref().unwrap().finalized_at, Some(10));

    let mut incoming = existing.clone();
    incoming.planning = None;
    incoming.updated_at = existing.updated_at + 1;
    merge_stale_session_metadata(&mut existing, incoming);
    assert!(existing.planning.is_some());

    let mut skeleton = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    let mut incoming = skeleton.clone();
    incoming.planning = marker(Some(10));
    incoming.updated_at = skeleton.updated_at + 1;
    assert!(merge_session_list_columns(&mut skeleton, incoming, false));
    assert_eq!(skeleton.planning.unwrap().finalized_at, Some(10));
}

/// User metadata versions protect selected configuration independently of
/// streaming timestamps and the provider's effective activation mark.
#[test]
fn older_metadata_cannot_overwrite_the_shared_selected_configuration() {
    let activated = ConfigActivation {
        generation: 1,
        revision: 3,
    };
    let mut existing = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    existing.metadata_revision = 3;
    existing.model = Some("gpt-6".into());
    existing.reasoning_effort = Some("low".into());
    existing.config_activation = Some(activated);

    // A newer save from a client that never saw the activation: its
    // requested pair loses, the mark stays.
    let mut incoming = existing.clone();
    incoming.metadata_revision = 2;
    incoming.model = Some("gpt-5.5".into());
    incoming.reasoning_effort = Some("high".into());
    incoming.config_activation = Some(ConfigActivation {
        generation: 1,
        revision: 1,
    });
    incoming.updated_at = existing.updated_at + 1;
    merge_stale_session_metadata(&mut existing, incoming);
    assert_eq!(existing.model.as_deref(), Some("gpt-6"));
    assert_eq!(existing.reasoning_effort.as_deref(), Some("low"));
    assert_eq!(existing.config_activation, Some(activated));

    let mut skeleton = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    skeleton.metadata_revision = 3;
    skeleton.model = Some("gpt-6".into());
    skeleton.reasoning_effort = Some("low".into());
    skeleton.config_activation = Some(activated);
    let mut incoming = skeleton.clone();
    incoming.metadata_revision = 2;
    incoming.model = Some("gpt-5.5".into());
    incoming.reasoning_effort = Some("high".into());
    incoming.config_activation = None;
    incoming.updated_at = skeleton.updated_at + 1;
    assert!(merge_session_list_columns(&mut skeleton, incoming, false));
    assert_eq!(skeleton.model.as_deref(), Some("gpt-6"));
    assert_eq!(skeleton.reasoning_effort.as_deref(), Some("low"));
    assert_eq!(skeleton.config_activation, Some(activated));

    // A newer shared metadata choice owns selected settings even while
    // the effective activation mark remains unchanged.
    let mut incoming = existing.clone();
    incoming.metadata_revision = 4;
    incoming.model = Some("gpt-5.5".into());
    incoming.config_activation = Some(activated);
    incoming.updated_at = existing.updated_at + 1;
    merge_stale_session_metadata(&mut existing, incoming);
    assert_eq!(existing.model.as_deref(), Some("gpt-5.5"));
    assert_eq!(existing.config_activation, Some(activated));
}

/// A live employee with no open turn gets a control prompt right away:
/// the queue's drain is the same kick a fresh prompt sends, and two
/// sends deliver in submission order.
#[test]
fn a_prompt_to_an_idle_employee_starts_a_turn() {
    use waku_protocol::boss::{BossOperation, EmployeeControl};
    let root = std::env::temp_dir().join(format!("boss-idle-wake-{}", Uuid::new_v4()));
    let (backend, supervisor, employee_id, _parent, child) = employee_finish_fixture(&root);
    backend.agent.note_user_stop(employee_id);
    for text in ["follow up", "and another"] {
        backend
            .handle_boss_operation(
                Some(supervisor),
                BossOperation::Control {
                    session_id: employee_id,
                    action: EmployeeControl::Prompt {
                        prompt: text.into(),
                        delivery: Some(AgentPromptDelivery::Queue),
                    },
                },
                &EventSink::detached(),
            )
            .unwrap();
    }
    let prompts = child.prompts.lock().clone();
    assert_eq!(prompts.len(), 2);
    assert!(prompts[0].contains("follow up"));
    assert!(prompts[1].contains("and another"));
    drop(prompts);
    assert!(!backend.agent.has_queued(employee_id));
    assert!(
        backend
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|session| session.id == employee_id)
            .is_some_and(|session| session.queued_messages.is_empty())
    );
    let _ = std::fs::remove_dir_all(root);
}

/// Boss default and explicit queue delivery both steer the running turn.
#[test]
fn a_supervisor_prompt_steers_the_running_turn() {
    use waku_protocol::boss::{BossOperation, EmployeeControl};
    let root = std::env::temp_dir().join(format!("boss-steer-default-{}", Uuid::new_v4()));
    let (backend, supervisor, employee_id, _parent, child) = employee_finish_fixture(&root);
    let mut settings = backend.settings.get();
    settings.agent_tools_enabled = true;
    backend.settings.replace(settings).unwrap();
    backend
        .agent
        .note_driver_event(employee_id, &DriverEvent::TurnStarted);
    let prompt = |delivery| {
        backend.handle_boss_operation(
            Some(supervisor),
            BossOperation::Control {
                session_id: employee_id,
                action: EmployeeControl::Prompt {
                    prompt: "redirect".into(),
                    delivery,
                },
            },
            &EventSink::detached(),
        )
    };
    prompt(None).unwrap();
    let steers = child.steers.lock().clone();
    assert_eq!(steers.len(), 1);
    assert!(steers[0].contains("redirect"));
    drop(steers);
    assert!(child.prompts.lock().is_empty());
    assert!(!backend.agent.has_queued(employee_id));
    // Explicit queue is normalized only for Boss-origin delivery.
    prompt(Some(AgentPromptDelivery::Queue)).unwrap();
    assert_eq!(child.steers.lock().len(), 2);
    assert!(!backend.agent.has_queued(employee_id));
    backend
        .agent_prompt(
            Some(supervisor),
            Some(employee_id),
            None,
            None,
            "CLI correction".into(),
            AgentPromptDelivery::Queue,
            EventSink::detached(),
        )
        .unwrap();
    assert_eq!(child.steers.lock().len(), 3);
    assert!(!backend.agent.has_queued(employee_id));
    backend.handle_boss_operation(Some(supervisor), BossOperation::Eval {
        script: format!("control(\"{employee_id}\", #{{type: \"prompt\", prompt: \"script correction\", delivery: \"queue\"}})"),
    }, &EventSink::detached()).unwrap();
    assert_eq!(child.steers.lock().len(), 4);
    assert!(!backend.agent.has_queued(employee_id));
    // Callerless human control retains explicit queue semantics.
    backend
        .handle_boss_operation(
            None,
            BossOperation::Control {
                session_id: employee_id,
                action: EmployeeControl::Prompt {
                    prompt: "human followup".into(),
                    delivery: Some(AgentPromptDelivery::Queue),
                },
            },
            &EventSink::detached(),
        )
        .unwrap();
    assert!(backend.agent.has_queued(employee_id));
    let _ = std::fs::remove_dir_all(root);
}

/// A prompt parked behind the employee's last turn outlives the expiry
/// the finish applies: its mirrored queue entry is the revive path's
/// backlog, so the next control prompt's wake drains it first — parked
/// and reviving prompts join into one envelope, in order.
#[test]
fn a_queued_prompt_survives_expiry_and_drains_before_the_revive_prompt() {
    use waku_protocol::boss::{BossOperation, EmployeeControl};
    let root = std::env::temp_dir().join(format!("boss-parked-finish-{}", Uuid::new_v4()));
    let (backend, supervisor, employee_id, _parent, child) = employee_finish_fixture(&root);
    backend
        .agent
        .note_driver_event(employee_id, &DriverEvent::TurnStarted);
    // Seed a legacy persisted queue entry without applying new Boss routing.
    backend
        .queue_agent_prompt(
            employee_id,
            "queued while working".into(),
            Some(supervisor),
            &EventSink::detached(),
        )
        .unwrap();
    assert!(child.prompts.lock().is_empty());
    backend
        .finish_boss_employee(
            employee_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    assert!(backend.boss.employee(employee_id).unwrap().expired());
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == employee_id)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        assert_eq!(session.queued_messages.len(), 1);
        assert_eq!(session.queued_messages[0].content, "queued while working");
    }
    // The expiry pass dropped the runtime; a revived prompt would
    // cold-start one in production — a control driver stands in here.
    backend.sessions.lock().insert(
        employee_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: Uuid::new_v4(),
            driver: DriverHandle::from_control(child.clone()),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.clone(),
        },
    );
    backend
        .handle_boss_operation(
            Some(supervisor),
            BossOperation::Control {
                session_id: employee_id,
                action: EmployeeControl::Prompt {
                    prompt: "revive prompt".into(),
                    delivery: Some(AgentPromptDelivery::Interrupt),
                },
            },
            &EventSink::detached(),
        )
        .unwrap();
    let prompts = child.prompts.lock().clone();
    assert_eq!(prompts.len(), 1);
    let envelope = &prompts[0];
    let parked_at = envelope.find("queued while working");
    let revive_at = envelope.find("revive prompt");
    assert!(parked_at.is_some() && revive_at.is_some());
    assert!(parked_at.unwrap() < revive_at.unwrap());
    let _ = std::fs::remove_dir_all(root);
}

/// The revive drain publishes on the session's runtime stream: a client
/// watching the employee's page adopts `promptSubmitted` into the resumed
/// turn and drops the parked chip on `queuedMessagesChanged`. Emitted on
/// the root event source instead, both target `(nil, nil)` and the hub
/// drops them — the stored turn exists but no attached or replaying
/// client ever learns it opened.
#[test]
fn a_revived_employee_prompt_reaches_session_subscribers() {
    use waku_protocol::boss::{BossOperation, EmployeeControl};
    let root = std::env::temp_dir().join(format!("boss-revive-events-{}", Uuid::new_v4()));
    let (backend, supervisor, employee_id, _parent, child) = employee_finish_fixture(&root);
    backend
        .finish_boss_employee(
            employee_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    // The expiry pass dropped the runtime; a revived prompt would
    // cold-start one in production — a control driver stands in here.
    let employee_runtime = Uuid::new_v4();
    backend.sessions.lock().insert(
        employee_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: employee_runtime,
            driver: DriverHandle::from_control(child.clone()),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.clone(),
        },
    );
    // `serve` installs the hub's root sink as the event source — scoped
    // to no session — so the stand-in runtime is registered on the hub
    // separately and the tap plays an attached client.
    let source = EventSink::detached();
    let _registered = source.begin_session_runtime(employee_id, employee_runtime);
    *backend.event_source.lock() = source.clone();
    let tapped = source.tapped_events();
    backend
        .handle_boss_operation(
            Some(supervisor),
            BossOperation::Control {
                session_id: employee_id,
                action: EmployeeControl::Prompt {
                    prompt: "revive prompt".into(),
                    delivery: Some(AgentPromptDelivery::Interrupt),
                },
            },
            &EventSink::detached(),
        )
        .unwrap();
    let kinds = std::iter::from_fn(|| tapped.try_recv().ok())
        .filter_map(|message| match message {
            crate::ServerMessage::Event(event) => Some(event),
            _ => None,
        })
        .filter(|event| event.session_id == employee_id)
        .map(|event| (event.runtime_id, event.event.kind))
        .collect::<Vec<_>>();
    assert!(
        kinds
            .iter()
            .any(|(runtime_id, kind)| *runtime_id == employee_runtime && kind == "promptSubmitted"),
        "expected promptSubmitted on the employee's stream, got {kinds:?}"
    );
    assert!(
        kinds
            .iter()
            .any(|(runtime_id, kind)| *runtime_id == employee_runtime
                && kind == "queuedMessagesChanged"),
        "expected queuedMessagesChanged on the employee's stream, got {kinds:?}"
    );
    let _ = std::fs::remove_dir_all(root);
}
/// Build a summon op over the shared fixture — `plan`/`item` vary,
/// everything else stays on the valid baseline the other summon
/// tests use.
fn summon_with_tag(
    persona: Uuid,
    project: &Path,
    plan: Option<String>,
    item: Option<Uuid>,
    request_id: Option<Uuid>,
) -> waku_protocol::boss::BossOperation {
    waku_protocol::boss::BossOperation::Summon {
        purpose: None,
        assignment_kind: Some(waku_protocol::boss::PlanAssignmentKind::Research),
        persona_id: Some(persona),

        job_title: "Tagged job".into(),
        prompt: "Summarize the diff".into(),
        project: project.display().to_string(),
        provider: Some(ProviderKind::Codex),
        model: None,
        reasoning_effort: None,
        service_tier: None,
        workspace: None,
        base_branch: None,
        adopt_worktree: None,
        permissions: None,
        boss_authority: false,
        work_goal: waku_protocol::boss::EmployeeGoal::Errand,
        icon: None,
        resources: None,
        allow_burst: false,
        group_id: None,
        priority: None,
        outcome_id: None,
        new_outcome: None,
        prerequisites: Vec::new(),
        after_success: None,
        finishes_outcome: false,
        needs_attention: false,
        plan,
        item,
        request_id,
    }
}

/// A plan record pushed straight into the Boss document — the
/// daemon path tests drive the service, not `createPlan`.
fn review_plan_fixture(backend: &WakuBackend, reference: &str) -> waku_protocol::boss::PlanReview {
    let file = backend.boss.plan_document_path(reference).unwrap();
    if !file.exists() {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "# Reviewed fixture\n").unwrap();
    }
    backend.boss.preview_plan(reference).unwrap().0
}

fn boss_plan(plan_file: &str, items: &[&str]) -> waku_protocol::boss::BossPlan {
    use waku_protocol::boss::{PlanItem, PlanItemState};
    waku_protocol::boss::BossPlan {
        approved_revisions: Vec::new(),
        id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        plan_file: plan_file.into(),
        idea: "Plan".into(),
        finalized_at: None,
        items: items
            .iter()
            .map(|title| PlanItem {
                id: Uuid::new_v4(),
                title: (*title).into(),
                state: PlanItemState::ToDo,
                history: Vec::new(),
            })
            .collect(),
        outcome: None,
        history: Vec::new(),
    }
}

/// Summon tagging resolves the plan and item at admission: the
/// stored link is the pair the group view consumes. The missing
/// provider binary fails the launch after the roster record lands,
/// the same path the worktree summon test relies on.
#[test]
fn boss_summon_plan_tag_persists_and_validates_references() {
    use waku_protocol::boss::{BossResult, PlanFailureKind, PlanOutcome};
    let root = std::env::temp_dir().join(format!("boss-summon-plan-{}", Uuid::new_v4()));
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let (backend, boss) = surface_test_backend(&root);
    backend.boss.set_session_id(boss).unwrap();
    let mut daemon_settings = backend.settings.get();
    daemon_settings.provider_binary_overrides.insert(
        ProviderKind::Codex,
        root.join("missing-codex").display().to_string(),
    );
    backend.settings.replace(daemon_settings).unwrap();
    let persona = backend.boss.document().personas[0].id;
    let events = EventSink::detached();

    // A still-open draft plan tags; the item link rides along.
    let plan = boss_plan("plans/auth.md", &["Probe", "Verify"]);
    let plan_id = plan.id;
    let plan_session = plan.session_id;
    let item = plan.items[0].id;
    backend.boss.add_plan(plan).unwrap();
    let result = backend.handle_boss_operation(
        Some(boss),
        summon_with_tag(persona, &project, Some("auth.md".into()), Some(item), None),
        &events,
    );
    assert!(result.is_err(), "the launch fails; admission tagged first");
    let employee = &backend.boss.document().employees[0];
    assert_eq!(employee.plan_id, Some(plan_id));
    assert_eq!(employee.item_id, Some(item));

    // Unknown plans, orphan items, and unknown items fail admission.
    let count = || backend.boss.document().employees.len();
    for (plan, item, want) in [
        (
            Some("plans/missing.md".into()),
            None,
            PlanFailureKind::MissingPlan,
        ),
        (None, Some(item), PlanFailureKind::Item),
        (
            Some("auth.md".into()),
            Some(Uuid::new_v4()),
            PlanFailureKind::Item,
        ),
    ] {
        let result = backend.handle_boss_operation(
            Some(boss),
            summon_with_tag(persona, &project, plan, item, None),
            &events,
        );
        assert!(
            matches!(result.unwrap(), BossResult::PlanRejected { error } if error.kind == want)
        );
        assert_eq!(count(), 1, "rejection added no employee");
    }

    // Marking the item done rejects new tags for it; the plan still
    // tags unallocated.
    backend
        .boss
        .set_plan_item_state(
            Some(boss),
            "plans/auth.md",
            item,
            waku_protocol::boss::PlanItemState::Done,
        )
        .unwrap();
    let result = backend.handle_boss_operation(
        Some(boss),
        summon_with_tag(persona, &project, Some("auth.md".into()), Some(item), None),
        &events,
    );
    assert!(
        matches!(result.unwrap(), BossResult::PlanRejected { error } if error.kind == PlanFailureKind::Item)
    );
    let result = backend.handle_boss_operation(
        Some(boss),
        summon_with_tag(persona, &project, Some("auth.md".into()), None, None),
        &events,
    );
    assert!(result.is_err(), "the launch fails; the tag still landed");
    let employee = &backend.boss.document().employees[1];
    assert_eq!(employee.plan_id, Some(plan_id));
    assert_eq!(employee.item_id, None);

    // A closed plan refuses every tag until reopened. Approving the
    // draft first moves it into the outcome lifecycle.
    backend.boss.set_plan_finalized_at(plan_session, 1).unwrap();
    backend
        .boss
        .set_plan_outcome(Some(boss), "plans/auth.md", PlanOutcome::Abandoned)
        .unwrap();
    let result = backend.handle_boss_operation(
        Some(boss),
        summon_with_tag(persona, &project, Some("auth.md".into()), None, None),
        &events,
    );
    assert!(
        matches!(result.unwrap(), BossResult::PlanRejected { error } if error.kind == PlanFailureKind::Lifecycle)
    );
    assert_eq!(count(), 2);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// `requestId` reuse with a different plan tag is a different summon —
/// the fingerprint covers the tag.
#[test]
fn boss_summon_request_id_fingerprint_covers_the_plan_tag() {
    let root = std::env::temp_dir().join(format!("boss-summon-fp-{}", Uuid::new_v4()));
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let (backend, boss) = surface_test_backend(&root);
    backend.boss.set_session_id(boss).unwrap();
    let mut daemon_settings = backend.settings.get();
    daemon_settings.provider_binary_overrides.insert(
        ProviderKind::Codex,
        root.join("missing-codex").display().to_string(),
    );
    backend.settings.replace(daemon_settings).unwrap();
    let persona = backend.boss.document().personas[0].id;
    let events = EventSink::detached();
    backend
        .boss
        .add_plan(boss_plan("plans/auth.md", &[]))
        .unwrap();
    backend
        .boss
        .add_plan(boss_plan("plans/billing.md", &[]))
        .unwrap();

    let request_id = Uuid::new_v4();
    let first = backend.handle_boss_operation(
        Some(boss),
        summon_with_tag(
            persona,
            &project,
            Some("auth.md".into()),
            None,
            Some(request_id),
        ),
        &events,
    );
    assert!(first.is_err(), "the launch fails; the record stands");
    // The identical retry returns the original, tag and all.
    let retry = backend.handle_boss_operation(
        Some(boss),
        summon_with_tag(
            persona,
            &project,
            Some("auth.md".into()),
            None,
            Some(request_id),
        ),
        &events,
    );
    assert!(matches!(
        retry.unwrap(),
        waku_protocol::boss::BossResult::Summoned { .. }
    ));
    assert_eq!(backend.boss.document().employees.len(), 1);
    // Same request id, different plan — a different summon.
    let conflict = backend.handle_boss_operation(
        Some(boss),
        summon_with_tag(
            persona,
            &project,
            Some("billing.md".into()),
            None,
            Some(request_id),
        ),
        &events,
    );
    assert!(conflict.unwrap_err().to_string().contains("already used"));
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// `control`'s `setPlan` re-tags an admitted employee through the
/// same validation a summon tag gets.
#[test]
fn boss_control_set_plan_retags_an_admitted_employee() {
    use waku_protocol::boss::{BossOperation, EmployeeControl};
    let root = std::env::temp_dir().join(format!("boss-retag-{}", Uuid::new_v4()));
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let (backend, boss) = surface_test_backend(&root);
    backend.boss.set_session_id(boss).unwrap();
    let mut daemon_settings = backend.settings.get();
    daemon_settings.provider_binary_overrides.insert(
        ProviderKind::Codex,
        root.join("missing-codex").display().to_string(),
    );
    backend.settings.replace(daemon_settings).unwrap();
    let persona = backend.boss.document().personas[0].id;
    let events = EventSink::detached();
    let plan = boss_plan("plans/auth.md", &["Probe"]);
    let item = plan.items[0].id;
    backend.boss.add_plan(plan).unwrap();
    backend
        .boss
        .add_plan(boss_plan("plans/billing.md", &[]))
        .unwrap();

    let _ = backend.handle_boss_operation(
        Some(boss),
        summon_with_tag(persona, &project, None, None, None),
        &events,
    );
    let employee = backend.boss.document().employees[0].session_id;
    let control = |action: EmployeeControl| {
        backend.handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id: employee,
                action,
            },
            &events,
        )
    };
    // Tag to plan + item, then re-tag to another plan — the item
    // link drops because it wasn't restated.
    control(EmployeeControl::SetPlan {
        plan: Some(Some("auth.md".into())),
        item: Some(Some(item)),
    })
    .unwrap();
    let record = &backend.boss.document().employees[0];
    assert_eq!(record.item_id, Some(item));
    control(EmployeeControl::SetPlan {
        plan: Some(Some("billing.md".into())),
        item: None,
    })
    .unwrap();
    let record = &backend.boss.document().employees[0];
    assert_eq!(
        record.plan_id,
        backend
            .boss
            .plan_for_file("plans/billing.md")
            .map(|plan| plan.id)
    );
    assert_eq!(record.item_id, None);
    // An item on another plan does not relink through this plan.
    assert!(
        control(EmployeeControl::SetPlan {
            plan: None,
            item: Some(Some(item)),
        })
        .is_err()
    );
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

fn rotation_boss(backend: &WakuBackend) -> Uuid {
    use waku_protocol::boss::{BossOperation, BossResult};
    let BossResult::Session { session, .. } = backend
        .handle_boss_operation(
            None,
            BossOperation::Open {
                provider: ProviderKind::Codex,
                model: Some("gpt-6.1-sol".into()),
                mode: Default::default(),
            },
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("expected boss chat")
    };
    session.id
}

/// A pending intent from a previous process. This exercises recovery without
/// pretending the current provider can start a new replacement.
fn install_pending_boss_rotation(backend: &WakuBackend, now: u64) {
    use waku_boss::boss_rotation::RotationJournal;
    let (identity, active) = backend.boss.identity_and_session();
    let active = active.unwrap();
    let (provider, model) = {
        let mut state = backend.task_state.lock();
        let session = state.session_mut(active).unwrap();
        backend.task_store.hydrate(session).unwrap();
        // Production anchors empty drafts before persisting the intent.
        if session.messages.is_empty() {
            session.push_message(MessageRole::System, "Boss coordination checkpoint.");
            session.messages.last_mut().unwrap().hidden = true;
        }
        let configuration = (session.provider, session.model.clone());
        backend.task_store.save(&mut state).unwrap();
        configuration
    };
    let mut journal = RotationJournal::load(&backend.boss_journal_path()).unwrap();
    journal.active_session_id = Some(active);
    journal
        .begin(identity.id, active, Uuid::new_v4(), now)
        .unwrap();
    let intent = journal.intent.as_mut().unwrap();
    intent.identity_digest = Some(backend.boss.identity_digest());
    intent.provider = Some(format!("{provider:?}"));
    intent.model = model;
    intent.provider_qualification = Some(backend.boss_provider_qualification(provider));
    journal.persist(&backend.boss_journal_path()).unwrap();
}

/// Seed a committed record from the pre-guard daemon for tests of stale
/// credentials, lineage dedupe and legacy receipts. This does not exercise or
/// qualify successor admission; production rotation must never use this path.
fn install_legacy_boss_rotation(backend: &WakuBackend, now: u64) -> anyhow::Result<()> {
    use waku_boss::{
        boss_rotation::RotationJournal,
        rotation_continuity::{ContinuityDeliveryKind, ContinuityLedger},
    };
    let (identity, active) = backend.boss.identity_and_session();
    let old = active.unwrap();
    let mut journal = RotationJournal::load(&backend.boss_journal_path())?;
    let next_id = Uuid::new_v4();
    journal.active_session_id = Some(old);
    journal.begin(identity.id, old, next_id, now)?;
    {
        let mut state = backend.task_state.lock();
        let source = state.session_mut(old).unwrap();
        backend.task_store.hydrate(source)?;
        let mut next = AgentSession::new(identity.id, source.provider);
        next.id = next_id;
        next.model = source.model.clone();
        next.title = identity.name;
        next.boss_managed = true;
        next.pending_provider_context = Some(format!(
            "<boss-session-rotation>Continue coordinating work from {old}</boss-session-rotation>"
        ));
        next.push_message(
            MessageRole::System,
            "Boss session refreshed; active work preserved.",
        );
        next.push_message(MessageRole::System, format!("<boss-rotation-link:{old}>"));
        next.messages.last_mut().unwrap().hidden = true;
        next.queued_messages = std::mem::take(&mut source.queued_messages);
        source.archived_at = Some(now);
        state.push_session(next);
        backend.task_store.save(&mut state)?;
    }
    ContinuityLedger::update(&backend.boss_continuity_path(), |ledger| {
        ledger.prepare(
            &format!("boss-handoff:{next_id}"),
            next_id,
            journal.generation + 1,
            ContinuityDeliveryKind::SessionHandoff,
            now,
        );
        ledger.resolve_rotation_request();
    })?;
    backend.boss.replace_session_id(old, next_id)?;
    journal.commit(now)?;
    journal.persist(&backend.boss_journal_path())?;
    backend.agent.migrate_queue(old, next_id);
    backend.agent.migrate_user_stop(old, next_id);
    Ok(())
}

#[test]
fn a_boss_steer_arriving_for_a_rotated_chat_is_queued_on_the_successor() {
    let root = std::env::temp_dir().join(format!("boss-steer-rotation-{}", Uuid::new_v4()));
    let (backend, _) = surface_test_backend(&root);
    let predecessor = rotation_boss(&backend);
    {
        let mut state = backend.task_state.lock();
        state.session_mut(predecessor).unwrap().context_usage = Some(crate::model::ContextUsage {
            tokens: 76,
            window: Some(100),
        });
        backend.task_store.save(&mut state).unwrap();
    }
    install_legacy_boss_rotation(&backend, crate::model::unix_time()).unwrap();
    let successor = backend.boss.identity_and_session().1.unwrap();
    assert_ne!(successor, predecessor);

    let queued = crate::model::QueuedMessage::new("Keep the release plan focused on QA");
    let queued_id = queued.id;
    let response = backend
        .handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id: predecessor,
                runtime_id: Uuid::new_v4(),
                command: Command::Steer {
                    prompt: queued.content.clone(),
                    hidden: false,
                    queued_message: Some(queued),
                },
            },
            EventSink::detached(),
            None,
        )
        .unwrap();
    assert!(matches!(response, ResponsePayload::Ack));

    let active = backend
        .task_store
        .load_session_detail(successor)
        .unwrap()
        .unwrap();
    assert!(active.queued_messages.iter().any(|message| {
        message.id == queued_id && message.content == "Keep the release plan focused on QA"
    }));
    drop(backend);
    remove_tree(root);
}

/// A steer echo that arrives on the retired chat after a refresh still owns
/// the parked chip the carry moved — the unmirror scans the lineage, so the
/// successor's parked copy drops instead of draining as a duplicate report.
#[test]
fn a_steer_echo_on_a_retired_boss_chat_unmirrors_the_carried_chip() {
    use waku_boss::rotation_continuity::ContinuityLedger;
    let root = std::env::temp_dir().join(format!("boss-steer-echo-rotation-{}", Uuid::new_v4()));
    let (backend, _) = surface_test_backend(&root);
    let predecessor = rotation_boss(&backend);
    let capture = Arc::new(CaptureDriver::default());
    // The report went out as a steer into the retired chat's parked turn —
    // its mirrored chip stayed queued awaiting the provider's echo.
    let chip = Uuid::new_v4();
    mirror_agent_queued_prompt(
        &backend.task_state,
        &backend.task_store,
        predecessor,
        chip,
        "employee report",
        None,
        true,
        None,
    )
    .unwrap();

    // An incident refresh carries the parked chip onto the successor while
    // the steer echo is still owed to the retired session id.
    let now = crate::model::unix_time();
    ContinuityLedger::update(&root.join("boss/continuity.json"), |ledger| {
        ledger.record_compaction_incident(predecessor, now, "provider compaction");
    })
    .unwrap();
    install_legacy_boss_rotation(&backend, now + 1).unwrap();
    let successor = backend.boss.identity_and_session().1.unwrap();
    assert_ne!(successor, predecessor);
    assert!(
        backend
            .task_store
            .load_session_detail(successor)
            .unwrap()
            .unwrap()
            .queued_messages
            .iter()
            .any(|queued| queued.id == chip),
        "the parked chip carried to the successor"
    );

    // The in-flight steer record rides the retired id; the echo resolving
    // it must drop the chip wherever the lineage holds it.
    assert!(backend.agent.record_pending_steer(
        predecessor,
        crate::agent::AgentPrompt {
            prompt: "employee report".into(),
            transport: None,
            sender: None,
            queued_id: Some(chip),
            submission_id: None,
            context: None,
            hidden: true,
            report_trigger: None,
        },
    ));
    let late_runtime = Uuid::new_v4();
    backend.sessions.lock().insert(
        predecessor,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id: late_runtime,
            driver: DriverHandle::from_control(capture),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: true,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.clone(),
        },
    );
    let (sender, receiver) = driver::test_event_channel();
    sender
        .send(DriverEvent::SteerAccepted {
            submission_id: None,
            message: "employee report".into(),
            sent_by_task: None,
            hidden: false,
            report_trigger: None,
        })
        .unwrap();
    drop(sender);
    forward_driver_events(
        predecessor,
        late_runtime,
        receiver,
        EventSink::detached(),
        DriverHandle::from_control(Arc::new(CaptureDriver::default())),
        backend.agent.clone(),
        backend.task_state.clone(),
        backend.task_store.clone(),
        backend.sessions.clone(),
        backend.runtime_lifecycles.clone(),
        backend.automations.clone(),
        backend.boss.clone(),
        backend.auto_prompts.clone(),
        backend.repo_maps.clone(),
        backend.data_dir.clone(),
    );

    let successor_detail = backend
        .task_store
        .load_session_detail(successor)
        .unwrap()
        .unwrap();
    assert!(
        successor_detail
            .queued_messages
            .iter()
            .all(|queued| queued.id != chip),
        "the carried chip dropped with the echo — nothing left to re-deliver"
    );
    drop(backend);
    remove_tree(root);
}

#[test]
fn employee_client_archive_remains_allowed_even_in_the_boss_project() {
    let root = std::env::temp_dir().join(format!("employee-archive-scope-{}", Uuid::new_v4()));
    let (backend, _, employee, _, _) = employee_finish_fixture(&root);
    let boss_project = backend.boss.identity_and_session().0.id;
    let mut incoming = {
        let mut state = backend.task_state.lock();
        let session = state.session_mut(employee).unwrap();
        session.boss_managed = true;
        session.project_id = boss_project;
        let incoming = session.clone();
        state.mark_session_dirty(employee);
        backend.task_store.save(&mut state).unwrap();
        incoming
    };
    incoming.updated_at += 10;
    incoming.archived_at = Some(incoming.updated_at);
    backend
        .handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id: Uuid::nil(),
                runtime_id: Uuid::nil(),
                command: Command::SaveTaskState {
                    projects: Vec::new(),
                    live_session_ids: Vec::new(),
                    sessions: vec![incoming],
                    session_tails: Vec::new(),
                },
            },
            EventSink::detached(),
            None,
        )
        .unwrap();
    assert!(
        backend
            .task_store
            .load_session_detail(employee)
            .unwrap()
            .unwrap()
            .archived_at
            .is_some()
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn active_boss_archive_is_rejected_from_client_saves_and_bulk_archive() {
    let root = std::env::temp_dir().join(format!("boss-archive-guard-{}", Uuid::new_v4()));
    let (backend, _) = surface_test_backend(&root);
    let active = rotation_boss(&backend);
    {
        let mut state = backend.task_state.lock();
        state
            .session_mut(active)
            .unwrap()
            .begin_turn("Prior conversation");
        state.mark_session_dirty(active);
        backend.task_store.save(&mut state).unwrap();
    }
    backend.archive_sessions(&[active]).unwrap();
    assert!(
        backend
            .task_state
            .lock()
            .session_mut(active)
            .unwrap()
            .archived_at
            .is_none()
    );
    for skeleton in [false, true] {
        let mut incoming = backend
            .task_state
            .lock()
            .session_mut(active)
            .unwrap()
            .clone();
        if skeleton {
            incoming = incoming.list_projection();
        }
        incoming.updated_at += 10;
        incoming.archived_at = Some(incoming.updated_at);
        backend
            .handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id: Uuid::nil(),
                    runtime_id: Uuid::nil(),
                    command: Command::SaveTaskState {
                        projects: Vec::new(),
                        live_session_ids: Vec::new(),
                        sessions: vec![incoming],
                        session_tails: Vec::new(),
                    },
                },
                EventSink::detached(),
                None,
            )
            .unwrap();
        assert!(
            backend
                .task_store
                .load_session_detail(active)
                .unwrap()
                .unwrap()
                .archived_at
                .is_none()
        );
    }
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn archived_active_boss_recovers_on_open_send_and_reconciliation() {
    let root = std::env::temp_dir().join(format!("boss-archive-recovery-{}", Uuid::new_v4()));
    let (backend, _) = surface_test_backend(&root);
    let active = rotation_boss(&backend);
    {
        let mut state = backend.task_state.lock();
        state
            .session_mut(active)
            .unwrap()
            .begin_turn("Prior conversation");
        state.mark_session_dirty(active);
        backend.task_store.save(&mut state).unwrap();
    }
    let capture = Arc::new(CaptureDriver::default());
    let runtime_id = Uuid::new_v4();
    backend.sessions.lock().insert(
        active,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id,
            driver: DriverHandle::from_control(capture.clone()),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: false,
            computer_use_available: false,
            provider: ProviderKind::Codex,
            cwd: root.clone(),
        },
    );
    let retired = Uuid::new_v4();
    {
        let mut state = backend.task_state.lock();
        let mut old = state.session_mut(active).unwrap().clone();
        old.id = retired;
        old.archived_at = Some(crate::model::unix_time());
        state.sessions.push(old);
        backend.task_store.save(&mut state).unwrap();
    }
    for recovery in ["open", "reconcile", "send"] {
        {
            let mut state = backend.task_state.lock();
            let session = state.session_mut(active).unwrap();
            session.archived_at = Some(crate::model::unix_time());
            session.push_message(MessageRole::System, "Preserve this conversation");
            state.mark_session_dirty(active);
            backend.task_store.save(&mut state).unwrap();
            if recovery == "reconcile" {
                // Restart loads a list projection; recovery must hydrate and
                // preserve the durable conversation before saving the repair.
                let session = state.session_mut(active).unwrap();
                *session = session.list_projection();
            }
        }
        match recovery {
            "open" => assert_eq!(rotation_boss(&backend), active),
            "reconcile" => backend
                .reconcile_boss_rotation(crate::model::unix_time())
                .unwrap(),
            "send" => {
                backend
                    .handle(
                        Request {
                            request_id: Uuid::new_v4(),
                            session_id: active,
                            runtime_id,
                            command: Command::Prompt {
                                runtime_mode: None,
                                prompt: "Continue coordinating".into(),
                                turn_id: None,
                                message_id: None,
                                hidden: false,
                                attachments: Vec::new(),
                            },
                        },
                        EventSink::detached(),
                        None,
                    )
                    .unwrap();
                assert_eq!(capture.prompts.lock().len(), 1);
            }
            _ => unreachable!(),
        }
        let stored = backend
            .task_store
            .load_session_detail(active)
            .unwrap()
            .unwrap();
        assert!(stored.archived_at.is_none());
        assert!(
            stored
                .messages
                .iter()
                .any(|message| message.content == "Preserve this conversation")
        );
        assert_eq!(backend.boss.identity_and_session().1, Some(active));
        assert!(
            backend
                .task_store
                .load_session_detail(retired)
                .unwrap()
                .unwrap()
                .archived_at
                .is_some()
        );
    }
    let _ = std::fs::remove_dir_all(root);
}

/// `/clear` retires the pointed chat without a handoff, removes every
/// earlier chat generation from the store, and keeps the boss's other
/// surfaces — planning sessions and employees — while the journal records
/// the swap so the removed ids stay fenced.
#[test]
fn clear_replaces_the_boss_chat_and_removes_retired_generations() {
    use crate::boss_rotation::RotationJournal;
    use waku_boss::boss_rotation::RotationCause;
    use waku_protocol::boss::{BossOperation, BossResult};
    let root = std::env::temp_dir().join(format!("boss-clear-{}", Uuid::new_v4()));
    let (backend, _) = surface_test_backend(&root);
    let events = EventSink::detached();
    let active = rotation_boss(&backend);
    let identity = backend.boss.document().identity.id;
    // Earlier generations and boss surfaces: a retired chat, a planning
    // session in the same workspace, and an employee task in a user project.
    let mut retired = AgentSession::new(identity, ProviderKind::Codex);
    retired.boss_managed = true;
    retired.archived_at = Some(1);
    let mut planning = AgentSession::new(identity, ProviderKind::Codex);
    planning.boss_managed = true;
    planning.planning = Some(crate::model::SessionPlanning {
        plan_file: "plans/auth.md".into(),
        idea: "Auth".into(),
        label: waku_protocol::WireTranslation::new("boss.planning_label", []),
        finalized_at: None,
    });
    let mut employee = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    employee.boss_managed = true;
    let mut report = crate::model::Message::new(crate::model::MessageRole::User, "old report");
    report.hidden = true;
    report.sent_by_task = Some(employee.id);
    let report_id = report.id;
    retired.messages.push(report);
    let queued = crate::model::QueuedMessage::agent("parked report", Some(employee.id));
    let queued_id = queued.id;
    retired.queued_messages.push(queued);
    {
        let mut state = backend.task_state.lock();
        state.push_session(retired.clone());
        state.push_session(planning.clone());
        state.push_session(employee.clone());
        backend.task_store.save(&mut state).unwrap();
    }
    // Scoped callers may not clear — the chat is the human's surface.
    assert!(
        backend
            .handle_boss_operation(Some(Uuid::new_v4()), BossOperation::Clear, &events)
            .is_err()
    );
    let BossResult::Session {
        session: cleared,
        project,
    } = backend
        .handle_boss_operation(None, BossOperation::Clear, &events)
        .unwrap()
    else {
        panic!("expected the fresh boss chat")
    };
    assert_ne!(cleared.id, active);
    assert_eq!(cleared.provider, ProviderKind::Codex);
    assert_eq!(cleared.model.as_deref(), Some("gpt-6.1-sol"));
    assert!(cleared.boss_managed);
    assert_eq!(cleared.project_id, identity);
    assert_eq!(project.id, identity);
    assert_eq!(backend.boss.document().session_id, Some(cleared.id));
    {
        let state = backend.task_state.lock();
        assert!(
            state
                .sessions
                .iter()
                .any(|session| session.id == cleared.id)
        );
        for gone in [active, retired.id] {
            assert!(
                !state.sessions.iter().any(|session| session.id == gone),
                "retired generation {gone} should be removed"
            );
        }
        assert!(
            state
                .sessions
                .iter()
                .any(|session| session.id == planning.id)
        );
        assert!(
            state
                .sessions
                .iter()
                .any(|session| session.id == employee.id)
        );
    }
    // The journal records the swap: the removed generations stay fenced by
    // name and the fresh chat is the tracked owner.
    let journal = RotationJournal::load(&backend.boss_journal_path()).unwrap();
    assert_eq!(journal.active_session_id, Some(cleared.id));
    let rotation = journal.rotations.last().expect("clear recorded a swap");
    assert_eq!(rotation.old_session_id, active);
    assert_eq!(rotation.new_session_id, cleared.id);
    assert_eq!(rotation.diagnostics.cause, RotationCause::Requested);
    assert!(backend.boss_fenced_chat(active));
    assert!(!backend.boss_fenced_chat(cleared.id));
    assert!(backend.boss.is_boss(cleared.id));
    assert!(backend.boss_lineage_message_landed(cleared.id, report_id));
    assert!(backend.boss_lineage_message_landed(cleared.id, queued_id));
    assert!(!backend.boss_lineage_message_landed(cleared.id, Uuid::new_v4()));
    // The chain survives bookkeeping: a second clear swaps again.
    let BossResult::Session {
        session: cleared_next,
        ..
    } = backend
        .handle_boss_operation(None, BossOperation::Clear, &events)
        .unwrap()
    else {
        panic!("expected the fresh boss chat")
    };
    assert_eq!(backend.boss.document().session_id, Some(cleared_next.id));
    assert_eq!(
        RotationJournal::load(&backend.boss_journal_path())
            .unwrap()
            .rotations
            .len(),
        2
    );
    {
        let state = backend.task_state.lock();
        assert!(
            state
                .sessions
                .iter()
                .any(|session| session.id == cleared_next.id)
        );
        assert!(
            !state
                .sessions
                .iter()
                .any(|session| session.id == cleared.id)
        );
    }
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn best_effort_boss_rotation_preserves_history_without_provider_qualification() {
    use waku_boss::{boss_rotation::RotationJournal, rotation_continuity::ContinuityLedger};
    let root = std::env::temp_dir().join(format!("boss-rotation-runtime-{}", Uuid::new_v4()));
    let (backend, _) = surface_test_backend(&root);
    let old = rotation_boss(&backend);
    {
        let mut state = backend.task_state.lock();
        let source = state.session_mut(old).unwrap();
        source.begin_turn("Keep supervising the release");
        source.finish_active_turn(TurnStatus::Completed);
        backend.task_store.save(&mut state).unwrap();
    }
    for event in [
        DriverEvent::UsageUpdated {
            context_tokens: Some(81),
            context_window: None,
        },
        DriverEvent::UsageUpdated {
            context_tokens: None,
            context_window: Some(100),
        },
    ] {
        record_boss_event(&backend.task_state, &backend.task_store, old, &event).unwrap();
    }
    assert!(
        backend
            .reconcile_boss_rotation(crate::model::unix_time())
            .is_ok()
    );
    let next = backend.boss.identity_and_session().1.unwrap();
    assert_ne!(old, next);
    assert!(
        backend
            .task_state
            .lock()
            .session_mut(old)
            .unwrap()
            .archived_at
            .is_some()
    );
    let journal = RotationJournal::load(&root.join("boss/rotation.json")).unwrap();
    assert!(journal.intent.is_none());
    assert_eq!(journal.rotations.len(), 1);
    assert_eq!(
        journal.rotations[0].mode,
        waku_boss::boss_rotation::RotationMode::BestEffort
    );
    let ledger = ContinuityLedger::load(&root.join("boss/continuity.json")).unwrap();
    assert!(ledger.frozen_coordinator.is_none());
    assert!(!backend.boss_incident_fenced(next));
    backend.ensure_coordinator_available(next).unwrap();
    assert!(backend.ensure_coordinator_available(old).is_err());
    drop(backend);
    remove_tree(root);
}

/// Regression: the retired session's event pump holds its lifecycle gate
/// across every delivered event, so retirement parks on it. The rotation's
/// commit and the Boss operation lock must not wait behind that gate —
/// while a stalled pump held it, every Boss chat prompt and boss command
/// ran out the client request timeout.
#[test]
fn boss_rotation_pause_does_not_wait_on_predecessor_event_pump() {
    let root = std::env::temp_dir().join(format!("boss-rotation-offlock-{}", Uuid::new_v4()));
    let (backend, _) = surface_test_backend(&root);
    let old = rotation_boss(&backend);
    install_pending_boss_rotation(&backend, crate::model::unix_time());
    {
        let mut state = backend.task_state.lock();
        state.session_mut(old).unwrap().context_usage = Some(crate::model::ContextUsage {
            tokens: 81,
            window: Some(100),
        });
        backend.task_store.save(&mut state).unwrap();
    }
    let lifecycle = backend.runtime_lifecycles.session(old);
    let gate = lifecycle.lock();
    assert!(
        backend
            .reconcile_boss_rotation(crate::model::unix_time())
            .is_err()
    );
    assert_eq!(backend.boss.identity_and_session().1, Some(old));
    assert!(
        backend
            .boss
            .try_operation_guard(std::time::Duration::from_secs(1))
            .is_some()
    );
    drop(gate);
    drop(backend);
    remove_tree(root);
}

#[test]
fn boss_rotation_pause_preserves_the_persisted_composer_draft() {
    let root = std::env::temp_dir().join(format!("boss-rotation-draft-{}", Uuid::new_v4()));
    let (backend, _) = surface_test_backend(&root);
    let mut settings = backend.settings.get();
    settings.composer_drafts_experiment_enabled = true;
    backend.settings.replace(settings).unwrap();
    let old = rotation_boss(&backend);
    install_pending_boss_rotation(&backend, crate::model::unix_time());
    // The client's incremental write path, not a hand-built file.
    backend
        .composer_drafts
        .apply_changes(vec![crate::persistence::ComposerDraftChange {
            target: crate::persistence::ComposerDraftTarget::Session { session_id: old },
            draft: Some(crate::persistence::ComposerDraft {
                text: "hold the release until QA lands".into(),
                attachments: vec![crate::persistence::ComposerDraftAttachment {
                    path: PathBuf::from("/tmp/notes.md"),
                    mention: "/tmp/notes.md".into(),
                    name: "notes.md".into(),
                    is_dir: false,
                    is_image: false,
                    blob_reference: None,
                    pasted_text_preview: None,
                    session_id: None,
                }],
                annotations: Vec::new(),
                inline_atoms: Vec::new(),
            }),
        }])
        .unwrap();
    {
        let mut state = backend.task_state.lock();
        let session = state.session_mut(old).unwrap();
        session.context_usage = Some(crate::model::ContextUsage {
            tokens: 81,
            window: Some(100),
        });
        backend.task_store.save(&mut state).unwrap();
    }
    assert!(
        backend
            .reconcile_boss_rotation(crate::model::unix_time())
            .is_err()
    );
    let next = backend.boss.identity_and_session().1.unwrap();
    assert_eq!(old, next);
    let drafts = backend.composer_drafts.load().unwrap();
    let carried = drafts
        .get(crate::persistence::ComposerDraftKey::Session(next))
        .expect("the draft stays on the paused current session");
    assert_eq!(carried.text, "hold the release until QA lands");
    assert_eq!(carried.attachments.len(), 1);
    // The carried draft runs the ordinary lifecycle afterward — a client
    // clearing the slot after submit (or discarding the draft) removes it.
    backend
        .composer_drafts
        .apply_changes(vec![crate::persistence::ComposerDraftChange {
            target: crate::persistence::ComposerDraftTarget::Session { session_id: next },
            draft: None,
        }])
        .unwrap();
    assert!(
        backend
            .composer_drafts
            .load()
            .unwrap()
            .get(crate::persistence::ComposerDraftKey::Session(next))
            .is_none()
    );
    drop(backend);
    remove_tree(root);
}

#[test]
fn boss_rotation_opt_out_and_exact_threshold_keep_the_current_chat() {
    let root = std::env::temp_dir().join(format!("boss-rotation-opt-out-{}", Uuid::new_v4()));
    let (backend, _) = surface_test_backend(&root);
    let old = rotation_boss(&backend);
    let mut settings = backend.settings.get();
    assert!(!settings.boss_rotation_disabled);
    assert!(
        !serde_json::from_value::<crate::DaemonSettings>(json!({}))
            .unwrap()
            .boss_rotation_disabled
    );
    {
        let mut state = backend.task_state.lock();
        let session = state.session_mut(old).unwrap();
        session.context_usage = Some(crate::model::ContextUsage {
            tokens: 75,
            window: Some(100),
        });
        backend.task_store.save(&mut state).unwrap();
    }
    backend
        .reconcile_boss_rotation(crate::model::unix_time())
        .unwrap();
    assert_eq!(backend.boss.identity_and_session().1, Some(old));
    settings.boss_rotation_disabled = true;
    backend.settings.replace(settings.clone()).unwrap();
    backend
        .task_state
        .lock()
        .session_mut(old)
        .unwrap()
        .context_usage
        .as_mut()
        .unwrap()
        .tokens = 76;
    backend
        .reconcile_boss_rotation(crate::model::unix_time())
        .unwrap();
    assert_eq!(backend.boss.identity_and_session().1, Some(old));
    settings.boss_rotation_disabled = false;
    backend.settings.replace(settings).unwrap();
    assert!(
        backend
            .reconcile_boss_rotation(crate::model::unix_time())
            .is_ok()
    );
    assert_ne!(backend.boss.identity_and_session().1, Some(old));
    drop(backend);
    remove_tree(root);
}

#[test]
fn boss_rotation_recovery_blocks_each_unvalidated_publication_boundary() {
    use crate::boss_rotation::RotationJournal;
    for boundary in 0..3 {
        let root = std::env::temp_dir().join(format!("boss-rotation-recovery-{}", Uuid::new_v4()));
        let (backend, _) = surface_test_backend(&root);
        let old = rotation_boss(&backend);
        {
            let mut state = backend.task_state.lock();
            state
                .session_mut(old)
                .unwrap()
                .push_message(MessageRole::System, "durable unfinished work");
            backend.task_store.save(&mut state).unwrap();
        }
        let next = Uuid::new_v4();
        let identity = backend.boss.identity_and_session().0;
        let mut journal = RotationJournal {
            active_session_id: Some(old),
            ..Default::default()
        };
        let now = crate::model::unix_time();
        journal.begin(identity.id, old, next, now).unwrap();
        let intent = journal.intent.as_mut().unwrap();
        intent.identity_digest = Some(backend.boss.identity_digest());
        intent.provider = Some(format!("{:?}", ProviderKind::Codex));
        intent.model = Some("gpt-6.1-sol".into());
        journal.persist(&root.join("boss/rotation.json")).unwrap();
        if boundary >= 1 {
            let mut staged = AgentSession::new(identity.id, ProviderKind::Codex);
            staged.id = next;
            staged.boss_managed = true;
            staged.model = Some("gpt-6.1-sol".into());
            staged.push_message(MessageRole::System, "staged checkpoint");
            staged.pending_provider_context = Some("unfinished work".into());
            let mut state = backend.task_state.lock();
            state.push_session(staged);
            backend.task_store.save(&mut state).unwrap();
        }
        if boundary == 2 {
            backend.boss.replace_session_id(old, next).unwrap();
        }
        drop(backend);
        let backend = WakuBackend::new(
            DaemonSettingsStore::open(root.join("settings.json")).unwrap(),
            StateStore::daemon(root.join("app.db")),
        )
        .unwrap();
        for _ in 0..2 {
            assert!(backend.reconcile_boss_rotation(now + 1).is_err());
        }
        assert_eq!(
            backend.boss.identity_and_session().1,
            Some(if boundary == 2 { next } else { old })
        );
        let journal = RotationJournal::load(&root.join("boss/rotation.json")).unwrap();
        assert_eq!(journal.generation, 0);
        assert!(journal.rotations.is_empty());
        assert_eq!(journal.intent.unwrap().new_session_id, next);
        assert!(
            backend
                .task_state
                .lock()
                .session_mut(old)
                .unwrap()
                .archived_at
                .is_none()
        );
        assert!(backend.sessions.lock().is_empty());
        drop(backend);
        remove_tree(root);
    }
}

#[test]
fn employee_tool_outputs_survive_48_hours_after_expiry_and_retirement() {
    let root = std::env::temp_dir().join(format!("employee-retention-{}", Uuid::new_v4()));
    let (backend, supervisor) = surface_test_backend(&root);
    backend.boss.set_session_id(supervisor).unwrap();
    let persona = backend.boss.document().personas[0].id;
    let employee = backend
        .boss
        .prepare_employee(
            supervisor,
            Some(persona),
            "Evidence".into(),
            None,
            false,
            waku_protocol::boss::EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    let id = employee.session_id;
    backend.boss.add_employee(employee).unwrap();
    let now = crate::model::unix_time();
    {
        let mut state = backend.task_state.lock();
        let mut child = AgentSession::new(state.sessions[0].project_id, ProviderKind::Codex);
        child.id = id;
        let turn = child.begin_turn("Run checks and read a file");
        child.finish_active_turn(crate::model::TurnStatus::Completed);
        child.archived_at = Some(now - ARCHIVED_SESSION_RETENTION_SECONDS - 1);
        child.transcript_blocks.push(TranscriptBlock {
            after_message: 1,
            turn_id: Some(turn),
            activities: vec![
                ActivityItem::new(
                    None,
                    crate::model::ActivityKind::Command,
                    "exec",
                    None,
                    true,
                )
                .with_arguments(Some("x".repeat(10_000)))
                .with_output(Some("checks passed: command evidence".into())),
                ActivityItem::new(
                    None,
                    crate::model::ActivityKind::Tool,
                    "Read file",
                    None,
                    true,
                )
                .with_output(Some("file evidence".into())),
            ],
        });
        state.push_session(child);
        backend.task_store.save(&mut state).unwrap();
    }
    backend
        .boss
        .set_employee_expired_at(id, now - 24 * 60 * 60)
        .unwrap();
    assert_eq!(backend.boss.retire_expired(now).unwrap().len(), 1);
    // Even an archive already older than the outer purge survives next day.
    backend.purge_expired_archived_sessions();
    assert!(
        backend
            .task_state
            .lock()
            .sessions
            .iter()
            .any(|session| session.id == id)
    );
    let document = backend.boss.document();
    for age in [24 * 60 * 60, EMPLOYEE_TRANSCRIPT_RETENTION_SECONDS] {
        let expired_at = document
            .retired_employees
            .iter()
            .find(|employee| employee.session_id == id)
            .unwrap()
            .expired_at
            .unwrap();
        let protected = protected_employee_transcripts(&document, expired_at + age);
        assert!(protected.contains(&id));
        assert_eq!(
            backend
                .task_store
                .prune_archived_session_details(now, 8, document.identity.id, &protected)
                .unwrap(),
            0
        );
        // Reopen storage, not a resident copy, and read through the boss's
        // actual transcript projection. Large exec arguments cannot hide output.
        let reopened = StateStore::daemon(root.join("app.db"));
        let mut restored = reopened.load().unwrap();
        let session = restored
            .sessions
            .iter_mut()
            .find(|session| session.id == id)
            .unwrap();
        reopened.hydrate(session).unwrap();
        for turn in [None, Some(1)] {
            let transcript = session.agent_transcript(turn);
            assert!(
                transcript
                    .items
                    .iter()
                    .any(|item| item.content.contains("command evidence"))
            );
            assert!(
                transcript
                    .items
                    .iter()
                    .any(|item| item.content.contains("file evidence"))
            );
        }
    }
    let expired_at = document
        .retired_employees
        .iter()
        .find(|employee| employee.session_id == id)
        .unwrap()
        .expired_at
        .unwrap();
    let protected = protected_employee_transcripts(
        &document,
        expired_at + EMPLOYEE_TRANSCRIPT_RETENTION_SECONDS + 1,
    );
    assert!(!protected.contains(&id));
    assert_eq!(
        backend
            .task_store
            .prune_archived_session_details(now, 8, document.identity.id, &protected)
            .unwrap(),
        1
    );
    std::fs::remove_dir_all(root).ok();
}

/// An outcome-backed employee ready to settle: the admission, employee
/// record, shell session, and captures mirror `employee_finish_fixture`
/// with an assignment attached — `finishes` designates the finisher.
fn outcome_employee_fixture(
    root: &Path,
    criteria: &str,
    finishes: bool,
    intent: Option<&str>,
) -> (WakuBackend, Uuid, Uuid, Uuid, Arc<CaptureDriver>) {
    let (backend, supervisor) = surface_test_backend(root);
    backend.boss.set_session_id(supervisor).unwrap();
    let outcome = backend
        .boss
        .create_outcome(None, "Make transfers fail cleanly", criteria)
        .unwrap();
    let persona = backend.boss.document().personas[0].id;
    let assignment = backend
        .boss
        .assignment_admission(
            Some(outcome.id),
            None,
            finishes,
            intent.map(str::to_owned),
            Vec::new(),
            None,
        )
        .unwrap()
        .unwrap();
    let mut employee = backend
        .boss
        .prepare_employee(
            supervisor,
            Some(persona),
            "Repair transfers".into(),
            None,
            false,
            waku_protocol::boss::EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    employee.assignment = Some(assignment);
    let employee_id = employee.session_id;
    backend.boss.add_employee(employee).unwrap();
    if finishes {
        backend
            .boss
            .designate_finisher(outcome.id, employee_id)
            .unwrap();
    }
    let mut child = AgentSession::new(
        backend.task_state.lock().sessions[0].project_id,
        ProviderKind::Codex,
    );
    child.id = employee_id;
    child.begin_turn("Repair transfers");
    child.push_message(crate::model::MessageRole::Assistant, "Done");
    child.finish_active_turn(TurnStatus::Completed);
    {
        let mut state = backend.task_state.lock();
        state.push_session(child);
        backend.task_store.save(&mut state).unwrap();
    }
    let parent_capture = Arc::new(CaptureDriver::default());
    let child_capture = Arc::new(CaptureDriver::default());
    for (id, capture) in [
        (supervisor, parent_capture.clone()),
        (employee_id, child_capture.clone()),
    ] {
        backend.sessions.lock().insert(
            id,
            RuntimeEntry {
                mode: Default::default(),
                _admission: None,
                plan_gate: None,
                runtime_id: Uuid::new_v4(),
                driver: DriverHandle::from_control(capture),
                stable: None,
                last_active: std::time::Instant::now(),
                resumable: false,
                computer_use_available: false,
                provider: ProviderKind::Codex,
                cwd: root.to_path_buf(),
            },
        );
    }
    (backend, supervisor, employee_id, outcome.id, parent_capture)
}

/// The designated finishing assignment closes its outcome and wakes
/// nobody — no prompt, no steer, no queued report — even on a work kind
/// whose success would otherwise report to the supervisor.
#[test]
fn a_finishing_assignment_completes_its_outcome_silently() {
    use waku_protocol::boss::EmployeeSettle;
    let root = std::env::temp_dir().join(format!("boss-finish-silent-{}", Uuid::new_v4()));
    let (backend, supervisor, employee_id, outcome, parent_capture) =
        outcome_employee_fixture(&root, "every failure names a cause", true, None);
    backend
        .finish_boss_employee(employee_id, false, EmployeeSettle::TurnFinished)
        .unwrap();
    let document = backend.boss.document();
    let task = document
        .outcomes
        .iter()
        .find(|entry| entry.id == outcome)
        .unwrap();
    assert_eq!(task.state, waku_protocol::boss::OutcomeState::Completed);
    assert!(task.evidence.is_some());
    assert!(task.handoffs.is_empty());
    assert!(parent_capture.prompts.lock().is_empty());
    assert!(parent_capture.steers.lock().is_empty());
    {
        let mut state = backend.task_state.lock();
        let session = state
            .sessions
            .iter_mut()
            .find(|session| session.id == supervisor)
            .unwrap();
        backend.task_store.hydrate(session).unwrap();
        assert!(
            session.queued_messages.is_empty(),
            "silent completion parks no report for the boss"
        );
    }
    let _ = std::fs::remove_dir_all(root);
}

/// An ordinary success keeps the outcome open, leaves the durable
/// handoff, and reports once with the captured intent.
#[test]
fn an_ordinary_assignment_success_reports_its_handoff() {
    use waku_protocol::boss::EmployeeSettle;
    let root = std::env::temp_dir().join(format!("boss-finish-handoff-{}", Uuid::new_v4()));
    let (backend, _supervisor, employee_id, outcome, parent_capture) =
        outcome_employee_fixture(&root, "", false, Some("Assign the repair next"));
    backend
        .finish_boss_employee(employee_id, false, EmployeeSettle::TurnFinished)
        .unwrap();
    let task = backend
        .boss
        .document()
        .outcomes
        .into_iter()
        .find(|entry| entry.id == outcome)
        .unwrap();
    assert_eq!(task.state, waku_protocol::boss::OutcomeState::Open);
    assert_eq!(task.handoffs.len(), 1);
    let prompts = parent_capture.prompts.lock();
    assert_eq!(prompts.len(), 1, "the handoff reports once");
    assert!(
        prompts[0].contains("Assign the repair next"),
        "{}",
        prompts[0]
    );
    assert!(
        prompts[0].contains(&task.handoffs[0].id.to_string()),
        "{}",
        prompts[0]
    );
    let _ = std::fs::remove_dir_all(root);
}

/// A finisher whose completion conditions are unmet reports the
/// conflict and leaves the outcome open — the boss decides what
/// remains.
#[test]
fn a_finishing_conflict_reports_and_leaves_the_outcome_open() {
    use waku_protocol::boss::EmployeeSettle;
    let root = std::env::temp_dir().join(format!("boss-finish-conflict-{}", Uuid::new_v4()));
    // The sibling lands first — the finishing-phase lock would refuse it
    // after the finisher's designation.
    let (backend, supervisor, _sibling, outcome, parent_capture) =
        outcome_employee_fixture(&root, "every failure names a cause", false, None);
    let persona = backend.boss.document().personas[0].id;
    let assignment = backend
        .boss
        .assignment_admission(Some(outcome), None, true, None, Vec::new(), None)
        .unwrap()
        .unwrap();
    let mut finisher = backend
        .boss
        .prepare_employee(
            supervisor,
            Some(persona),
            "Verify and land".into(),
            None,
            false,
            waku_protocol::boss::EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    finisher.assignment = Some(assignment);
    let finisher_id = finisher.session_id;
    backend.boss.add_employee(finisher).unwrap();
    backend
        .boss
        .designate_finisher(outcome, finisher_id)
        .unwrap();
    let mut child = AgentSession::new(
        backend.task_state.lock().sessions[0].project_id,
        ProviderKind::Codex,
    );
    child.id = finisher_id;
    child.begin_turn("Verify and land");
    child.push_message(crate::model::MessageRole::Assistant, "Done");
    child.finish_active_turn(TurnStatus::Completed);
    {
        let mut state = backend.task_state.lock();
        state.push_session(child);
        backend.task_store.save(&mut state).unwrap();
    }
    let finisher = finisher_id;
    backend
        .finish_boss_employee(finisher, false, EmployeeSettle::TurnFinished)
        .unwrap();
    let task = backend
        .boss
        .document()
        .outcomes
        .into_iter()
        .find(|entry| entry.id == outcome)
        .unwrap();
    assert_eq!(task.state, waku_protocol::boss::OutcomeState::Open);
    assert!(task.completion_conflict.is_some());
    let prompts = parent_capture.prompts.lock();
    assert_eq!(prompts.len(), 1, "the conflict reaches the boss");
    assert!(
        prompts[0].contains("completion was refused"),
        "{}",
        prompts[0]
    );
    let _ = std::fs::remove_dir_all(root);
}

/// Cancelling an outcome stops its live assignments — the record lands
/// cancelled and the in-flight work expires as stopped, never reviving
/// the parent.
#[test]
fn a_cancelled_outcome_stops_its_live_assignments() {
    use waku_protocol::boss::{BossOperation, EmployeeSettle, OutcomeState};
    let root = std::env::temp_dir().join(format!("boss-outcome-cancel-{}", Uuid::new_v4()));
    let (backend, _supervisor, employee_id, outcome, _parent) =
        outcome_employee_fixture(&root, "criteria", false, None);
    backend
        .handle_boss_operation(
            None,
            BossOperation::SetOutcomeState {
                outcome,
                state: OutcomeState::Cancelled,
                evidence: Some("superseded".into()),
            },
            &EventSink::detached(),
        )
        .unwrap();
    let document = backend.boss.document();
    let task = document
        .outcomes
        .iter()
        .find(|entry| entry.id == outcome)
        .unwrap();
    assert_eq!(task.state, OutcomeState::Cancelled);
    let employee = backend.boss.employee(employee_id).unwrap();
    assert!(employee.cancelled);
    assert!(employee.expired(), "the live assignment was stopped");
    // A late settle cannot reopen the cancelled outcome.
    backend
        .finish_boss_employee(employee_id, false, EmployeeSettle::TurnFinished)
        .ok();
    assert_eq!(
        backend
            .boss
            .document()
            .outcomes
            .iter()
            .find(|entry| entry.id == outcome)
            .unwrap()
            .state,
        OutcomeState::Cancelled
    );
    let _ = std::fs::remove_dir_all(root);
}

/// Completing an outcome retires the tickets still queued behind it —
/// readiness gates dispatch on an open outcome, so they could never
/// start. The ticket expires cancelled like a supervisor stop.
#[test]
fn a_completed_outcome_stops_its_queued_tickets() {
    use waku_protocol::boss::{BossOperation, EmployeeLifecycle, OutcomeState};
    let root = std::env::temp_dir().join(format!("boss-outcome-complete-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");
    let outcome = backend
        .boss
        .create_outcome(None, "Keep the queue honest", "criteria")
        .unwrap()
        .id;
    let mut op = summon_op(
        &backend,
        &root,
        "queued follow-up",
        ProviderKind::Codex,
        Some("gpt-5.5"),
    );
    if let BossOperation::Summon { outcome_id, .. } = &mut op {
        *outcome_id = Some(outcome);
    }
    let waku_protocol::boss::BossResult::Summoned { session_id, .. } = backend
        .handle_boss_operation(Some(boss), op, &EventSink::detached())
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(
        backend.boss.employee(session_id).unwrap().lifecycle(),
        EmployeeLifecycle::Queued
    );
    backend
        .handle_boss_operation(
            None,
            BossOperation::SetOutcomeState {
                outcome,
                state: OutcomeState::Completed,
                evidence: Some("met".into()),
            },
            &EventSink::detached(),
        )
        .unwrap();
    let ticket = backend.boss.employee(session_id).unwrap();
    assert!(ticket.cancelled);
    assert_eq!(ticket.lifecycle(), EmployeeLifecycle::Expired);
    let _ = std::fs::remove_dir_all(root);
}

/// Resolving a handoff with `completeOutcome` retires the same stranded
/// queue a direct completion does.
#[test]
fn a_complete_outcome_decision_stops_its_queued_tickets() {
    use waku_protocol::boss::{
        BossOperation, BossResult, EmployeeLifecycle, EmployeeSettle, HandoffDecision, OutcomeState,
    };
    let root = std::env::temp_dir().join(format!("boss-outcome-handoff-{}", Uuid::new_v4()));
    let (backend, supervisor, worker, outcome, _parent) =
        outcome_employee_fixture(&root, "criteria", false, Some("verify next"));
    // A linked ticket stays queued behind the held model slot.
    *backend.broker_root.lock() = Some(root.join("broker"));
    set_model_policy(&backend, ProviderKind::Codex, "gpt-5.5", 1, 1);
    hold_model_slot(&backend, ProviderKind::Codex, "gpt-5.5");
    let mut op = summon_op(
        &backend,
        &root,
        "queued follow-up",
        ProviderKind::Codex,
        Some("gpt-5.5"),
    );
    if let BossOperation::Summon { outcome_id, .. } = &mut op {
        *outcome_id = Some(outcome);
    }
    let BossResult::Summoned {
        session_id: queued, ..
    } = backend
        .handle_boss_operation(Some(supervisor), op, &EventSink::detached())
        .unwrap()
    else {
        panic!("expected a summoned result")
    };
    assert_eq!(
        backend.boss.employee(queued).unwrap().lifecycle(),
        EmployeeLifecycle::Queued
    );
    // The worker's success leaves the pending handoff to decide.
    backend
        .finish_boss_employee(worker, false, EmployeeSettle::TurnFinished)
        .unwrap();
    let handoff = backend
        .boss
        .document()
        .outcomes
        .iter()
        .find(|entry| entry.id == outcome)
        .unwrap()
        .handoffs[0]
        .id;
    backend
        .handle_boss_operation(
            Some(supervisor),
            BossOperation::ResolveHandoff {
                outcome,
                handoff,
                decision: HandoffDecision::CompleteOutcome {
                    evidence: "the result already achieved the outcome".into(),
                },
            },
            &EventSink::detached(),
        )
        .unwrap();
    assert_eq!(
        backend
            .boss
            .document()
            .outcomes
            .iter()
            .find(|entry| entry.id == outcome)
            .unwrap()
            .state,
        OutcomeState::Completed
    );
    let ticket = backend.boss.employee(queued).unwrap();
    assert!(ticket.cancelled);
    assert_eq!(ticket.lifecycle(), EmployeeLifecycle::Expired);
    let _ = std::fs::remove_dir_all(root);
}

/// `history search` is the boss's retained-record sweep: a natural-language
/// question ranks a paraphrased passage, and employee, retired-employee,
/// earlier Boss chat, planning, and archived task records each return under
/// their own kind with navigable ids, excerpts, and honest coverage.
#[test]
fn boss_history_search_surfaces_paraphrased_archived_and_retired_sources() {
    use waku_protocol::model::{AgentHistorySearchResult, HistorySourceKind, SessionPlanning};
    let root = std::env::temp_dir().join(format!("waku-hist-boss-{}", Uuid::new_v4()));
    let (backend, boss_id) = surface_test_backend(&root);
    let mut settings = backend.settings.get();
    settings.agent_tools_enabled = true;
    backend.settings.replace(settings).unwrap();
    backend.boss.set_session_id(boss_id).unwrap();
    let document = backend.boss.document();
    let boss_project = document.identity.id;
    let boss_name = document.identity.name.clone();
    let project_id = backend.task_state.lock().sessions[0].project_id;
    let persona = document.personas[0].id;
    let now = crate::model::unix_time();

    // The Zed-sync paraphrase the plan pinned: the employee reported on
    // "the upstream sync", never typing the literal phrase "zed upgrade".
    let employee = backend
        .boss
        .prepare_employee(
            boss_id,
            Some(persona),
            "Editor sync".into(),
            None,
            false,
            waku_protocol::boss::EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    let employee_id = employee.session_id;
    let employee_name = employee.identity.name.clone();
    backend.boss.add_employee(employee).unwrap();

    // A retired employee — expired off the roster, transcript retained.
    let retired = backend
        .boss
        .prepare_employee(
            boss_id,
            Some(persona),
            "Upgrade notes".into(),
            None,
            false,
            waku_protocol::boss::EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    let retired_id = retired.session_id;
    backend.boss.add_employee(retired).unwrap();
    backend.boss.set_employee_expired_at(retired_id, 1).unwrap();
    assert_eq!(backend.boss.retire_expired(3_601).unwrap().len(), 1);

    let (old_boss_id, planning_id, archived_id, foreign_id) = {
        let mut state = backend.task_state.lock();
        let mut child = AgentSession::new(project_id, ProviderKind::Codex);
        child.id = employee_id;
        child.boss_managed = true;
        child.begin_turn("Sync the editor to the newest upstream");
        child.push_message(
            MessageRole::Assistant,
            "Upstream highlights for Goddard: the new zed build ships a faster sync pipeline",
        );
        child.finish_active_turn(crate::model::TurnStatus::Completed);
        state.push_session(child);

        let mut retired_child = AgentSession::new(project_id, ProviderKind::Codex);
        retired_child.id = retired_id;
        retired_child.boss_managed = true;
        retired_child.archived_at = Some(now - 3_600);
        retired_child.begin_turn("Review the zed highlights");
        retired_child.push_message(
            MessageRole::Assistant,
            "zed highlights verified against the upstream release",
        );
        retired_child.finish_active_turn(crate::model::TurnStatus::Completed);
        state.push_session(retired_child);

        // An earlier Boss chat — a rotation predecessor, archived.
        let mut old_boss = AgentSession::new(boss_project, ProviderKind::Codex);
        old_boss.boss_managed = true;
        old_boss.archived_at = Some(now - 7_200);
        old_boss.begin_turn("what did the zed sync give us — earlier chat");
        old_boss.push_message(MessageRole::Assistant, "highlights digest noted");
        old_boss.finish_active_turn(crate::model::TurnStatus::Completed);
        let old_boss_id = old_boss.id;
        state.push_session(old_boss);

        // A planning session in the Boss project.
        let mut planning = AgentSession::new(boss_project, ProviderKind::Codex);
        planning.boss_managed = true;
        planning.planning = Some(SessionPlanning {
            plan_file: "plans/history.md".into(),
            idea: "History".into(),
            label: waku_protocol::WireTranslation::new("boss.planning_label", []),
            finalized_at: None,
        });
        planning.begin_turn("plan the zed upgrade highlights page");
        planning.finish_active_turn(crate::model::TurnStatus::Completed);
        let planning_id = planning.id;
        state.push_session(planning);

        // An archived ordinary task in the project.
        let mut archived = AgentSession::new(project_id, ProviderKind::Codex);
        archived.archived_at = Some(now - 100);
        archived.begin_turn("zed upgrade highlights thread");
        archived.finish_active_turn(crate::model::TurnStatus::Completed);
        let archived_id = archived.id;
        state.push_session(archived);

        // A foreign project's task — in scope for the boss only.
        let other_project = Project::from_path(root.join("other"));
        let mut foreign = AgentSession::new(other_project.id, ProviderKind::Codex);
        foreign.begin_turn("zed highlights in the other project");
        foreign.finish_active_turn(crate::model::TurnStatus::Completed);
        let foreign_id = foreign.id;
        state.projects.push(other_project);
        state.push_session(foreign);
        backend.task_store.save(&mut state).unwrap();
        (old_boss_id, planning_id, archived_id, foreign_id)
    };

    let search = |query: &str,
                  project: Option<&str>,
                  person: Option<&str>,
                  after: Option<&str>,
                  before: Option<&str>,
                  kind: Option<HistorySourceKind>,
                  limit: Option<usize>,
                  offset: usize|
     -> AgentHistorySearchResult {
        match backend
            .agent_history_search(
                Some(boss_id),
                Uuid::nil(),
                query,
                project,
                person,
                after,
                before,
                kind,
                limit,
                offset,
            )
            .unwrap()
        {
            ResponsePayload::AgentHistorySearch { result } => result,
            other => panic!("unexpected payload {other:?}"),
        }
    };
    fn hit<'a>(
        result: &'a AgentHistorySearchResult,
        task: Uuid,
    ) -> &'a waku_protocol::model::AgentHistorySearchHit {
        result
            .hits
            .iter()
            .find(|hit| hit.task_id == task)
            .unwrap_or_else(|| panic!("expected a hit for {task}"))
    }

    // The original question — its terms overlap every evidence record even
    // though the answer is phrased as "upstream".
    let result = search(
        "what highlights did the goddard zed upgrade give us",
        None,
        None,
        None,
        None,
        None,
        None,
        0,
    );
    assert!(result.coverage.scope.contains("every project"));
    assert!(result.coverage.includes_archived);
    assert_eq!(result.coverage.sources_scanned, 7);
    assert_eq!(result.coverage.sources_matched, 6);
    assert!(!result.coverage.truncated);
    assert_eq!(result.coverage.next_offset, None);
    assert_eq!(result.coverage.excluded_by_access, 0);
    assert!(
        result
            .coverage
            .notes
            .iter()
            .any(|note| note.contains("purged"))
    );

    // Every hit is a navigable source: task id, message id, kind, dates.
    let employee_hit = hit(&result, employee_id);
    assert_eq!(employee_hit.kind, HistorySourceKind::Employee);
    assert_eq!(employee_hit.person.as_deref(), Some(employee_name.as_str()));
    assert_eq!(employee_hit.job_title.as_deref(), Some("Editor sync"));
    assert_eq!(employee_hit.employee_expired, Some(false));
    assert!(!employee_hit.archived);
    assert!(employee_hit.excerpt.contains("Upstream highlights"));
    assert!(employee_hit.excerpt_matched);
    assert!(!employee_hit.message_id.is_nil());

    let retired_hit = hit(&result, retired_id);
    assert_eq!(retired_hit.kind, HistorySourceKind::Employee);
    assert_eq!(retired_hit.employee_expired, Some(true));
    assert!(retired_hit.archived);

    let boss_hit = hit(&result, old_boss_id);
    assert_eq!(boss_hit.kind, HistorySourceKind::Boss);
    assert_eq!(boss_hit.person.as_deref(), Some(boss_name.as_str()));
    assert!(boss_hit.archived);

    assert_eq!(hit(&result, planning_id).kind, HistorySourceKind::Plan);
    let archived_hit = hit(&result, archived_id);
    assert_eq!(archived_hit.kind, HistorySourceKind::Task);
    assert!(archived_hit.archived);
    assert_eq!(hit(&result, foreign_id).kind, HistorySourceKind::Task);

    // Kind and person filters narrow the corpus itself — the coverage
    // numbers follow the narrowed scan.
    let employees_only = search(
        "zed",
        None,
        None,
        None,
        None,
        Some(HistorySourceKind::Employee),
        None,
        0,
    );
    assert_eq!(employees_only.coverage.sources_scanned, 2);
    assert_eq!(employees_only.hits.len(), 2);
    assert!(
        employees_only
            .hits
            .iter()
            .all(|hit| hit.kind == HistorySourceKind::Employee)
    );

    let named = search("zed", None, Some(&employee_name), None, None, None, None, 0);
    assert_eq!(named.hits.len(), 1);
    assert_eq!(named.hits[0].task_id, employee_id);
    // "boss" resolves to the Boss identity — its chat history and planning
    // sessions, and the coverage note reports the combination.
    let boss_records = search("zed", None, Some("boss"), None, None, None, None, 0);
    assert!(
        boss_records
            .hits
            .iter()
            .all(|hit| matches!(hit.kind, HistorySourceKind::Boss | HistorySourceKind::Plan))
    );
    assert_eq!(boss_records.coverage.sources_scanned, 3);
    assert!(
        backend
            .agent_history_search(
                Some(boss_id),
                Uuid::nil(),
                "zed",
                None,
                Some("no such person"),
                None,
                None,
                None,
                None,
                0,
            )
            .is_err()
    );

    // A project filter narrows by name; date bounds empty the scan without
    // pretending nothing exists — scanned stays honest.
    let project_name = backend
        .task_state
        .lock()
        .projects
        .iter()
        .find(|project| project.id == project_id)
        .unwrap()
        .name
        .clone();
    let filtered = search("zed", Some(&project_name), None, None, None, None, None, 0);
    assert!(filtered.hits.iter().all(|hit| hit.project == project_name));
    let empty = search("zed", None, None, Some("2999-01-01"), None, None, None, 0);
    assert!(empty.hits.is_empty());
    assert_eq!(empty.coverage.sources_matched, 0);
    assert_eq!(empty.coverage.sources_scanned, 7);
    assert!(
        backend
            .agent_history_search(
                Some(boss_id),
                Uuid::nil(),
                "zed",
                None,
                None,
                Some("2999-01-01"),
                Some("2020-01-01"),
                None,
                None,
                0,
            )
            .is_err(),
        "a before bound before the after bound is an error"
    );

    // Paging continues rather than truncating silently.
    let page = search("zed", None, None, None, None, None, Some(2), 0);
    assert_eq!(page.hits.len(), 2);
    assert!(page.coverage.truncated);
    assert_eq!(page.coverage.next_offset, Some(2));
    let rest = search("zed", None, None, None, None, None, Some(2), 2);
    assert_eq!(
        page.hits
            .iter()
            .chain(rest.hits.iter())
            .map(|hit| hit.task_id)
            .collect::<std::collections::HashSet<_>>()
            .len(),
        page.hits.len() + rest.hits.len()
    );

    // Nothing was revived: archives stay archived, the retired employee
    // stays off the roster, and no session moved.
    {
        let state = backend.task_state.lock();
        for id in [retired_id, old_boss_id, archived_id] {
            assert!(
                state
                    .sessions
                    .iter()
                    .find(|session| session.id == id)
                    .is_some_and(|session| session.archived_at.is_some()),
                "history search must not unarchive {id}"
            );
        }
    }
    assert!(backend.boss.employee(retired_id).is_none());
    assert!(
        backend
            .boss
            .document()
            .retired_employees
            .iter()
            .any(|employee| employee.session_id == retired_id)
    );
    std::fs::remove_dir_all(root).ok();
}

/// An ordinary task's history search is its own project's transcripts:
/// foreign projects are refused by name, boss-managed records in the same
/// project are disclosed as access-excluded rather than silently dropped,
/// and nothing is revived.
#[test]
fn task_history_search_stays_in_scope_and_discloses_exclusions() {
    use waku_protocol::model::{AgentHistorySearchResult, HistorySourceKind};
    let root = std::env::temp_dir().join(format!("waku-hist-task-{}", Uuid::new_v4()));
    let (backend, boss_id) = surface_test_backend(&root);
    let mut settings = backend.settings.get();
    settings.agent_tools_enabled = true;
    backend.settings.replace(settings).unwrap();
    backend.boss.set_session_id(boss_id).unwrap();
    let persona = backend.boss.document().personas[0].id;
    let employee = backend
        .boss
        .prepare_employee(
            boss_id,
            Some(persona),
            "Editor sync".into(),
            None,
            false,
            waku_protocol::boss::EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    let employee_id = employee.session_id;
    let employee_name = employee.identity.name.clone();
    backend.boss.add_employee(employee).unwrap();

    let (worker_id, sibling_id, archived_id) = {
        let mut state = backend.task_state.lock();
        let project_id = state.sessions[0].project_id;
        // The seeded session is the live Boss chat — managed, like a real
        // one, so a project task cannot treat it as a plain transcript.
        state.sessions[0].boss_managed = true;
        let mut worker = AgentSession::new(project_id, ProviderKind::Codex);
        worker.begin_turn("routine maintenance");
        worker.finish_active_turn(crate::model::TurnStatus::Completed);
        let worker_id = worker.id;
        state.push_session(worker);
        let mut sibling = AgentSession::new(project_id, ProviderKind::Codex);
        sibling.begin_turn("the zed sync notes");
        sibling.finish_active_turn(crate::model::TurnStatus::Completed);
        let sibling_id = sibling.id;
        state.push_session(sibling);
        let mut archived = AgentSession::new(project_id, ProviderKind::Codex);
        archived.archived_at = Some(crate::model::unix_time() - 100);
        archived.begin_turn("archived zed highlights");
        archived.finish_active_turn(crate::model::TurnStatus::Completed);
        let archived_id = archived.id;
        state.push_session(archived);
        // The employee's record sits in the same project but stays
        // boss-managed — the task may not open it.
        let mut child = AgentSession::new(project_id, ProviderKind::Codex);
        child.id = employee_id;
        child.boss_managed = true;
        child.begin_turn("zed employee report");
        child.finish_active_turn(crate::model::TurnStatus::Completed);
        state.push_session(child);
        backend.task_store.save(&mut state).unwrap();
        (worker_id, sibling_id, archived_id)
    };

    let search = |query: &str,
                  project: Option<&str>,
                  person: Option<&str>,
                  kind: Option<HistorySourceKind>|
     -> AgentHistorySearchResult {
        match backend
            .agent_history_search(
                Some(worker_id),
                Uuid::nil(),
                query,
                project,
                person,
                None,
                None,
                kind,
                None,
                0,
            )
            .unwrap()
        {
            ResponsePayload::AgentHistorySearch { result } => result,
            other => panic!("unexpected payload {other:?}"),
        }
    };

    // In-scope: the project's own tasks, archived ones included. The
    // employee record and the Boss chat are counted as access-excluded,
    // never returned.
    let result = search("zed", None, None, None);
    let mut found = result
        .hits
        .iter()
        .map(|hit| hit.task_id)
        .collect::<Vec<_>>();
    found.sort();
    let mut expected = vec![sibling_id, archived_id];
    expected.sort();
    assert_eq!(found, expected);
    assert!(
        result
            .hits
            .iter()
            .all(|hit| hit.kind == HistorySourceKind::Task)
    );
    assert_eq!(result.coverage.excluded_by_access, 2);
    assert!(
        result
            .coverage
            .notes
            .iter()
            .any(|note| note.contains("outside this credential"))
    );
    assert!(
        result.coverage.scope.contains("project"),
        "the scope statement names what was searched"
    );

    // Naming a foreign project is an error, and naming the employee keeps
    // its record out — disclosed, not silently empty.
    assert!(
        backend
            .agent_history_search(
                Some(worker_id),
                Uuid::nil(),
                "zed",
                Some("other"),
                None,
                None,
                None,
                None,
                None,
                0,
            )
            .is_err()
    );
    let named = search("zed", None, Some(&employee_name), None);
    assert!(named.hits.is_empty());
    assert_eq!(named.coverage.excluded_by_access, 1);
    assert_eq!(named.coverage.sources_scanned, 0);
    // Boss-managed records are not a task's corpus even by kind.
    let employees = search("zed", None, None, Some(HistorySourceKind::Employee));
    assert!(employees.hits.is_empty());
    assert_eq!(employees.coverage.excluded_by_access, 1);

    // The search left the archive and the employee record untouched.
    let state = backend.task_state.lock();
    assert!(
        state
            .sessions
            .iter()
            .find(|session| session.id == archived_id)
            .is_some_and(|session| session.archived_at.is_some())
    );
    drop(state);
    std::fs::remove_dir_all(root).ok();
}

/// An employee's history search is its own record plus the employees it
/// supervises — never its supervisor's chat, a sibling employee, or the
/// project's plain tasks.
#[test]
fn employee_history_search_reaches_itself_and_supervised_only() {
    use waku_protocol::model::AgentHistorySearchResult;
    let root = std::env::temp_dir().join(format!("waku-hist-emp-{}", Uuid::new_v4()));
    let (backend, boss_id) = surface_test_backend(&root);
    let mut settings = backend.settings.get();
    settings.agent_tools_enabled = true;
    backend.settings.replace(settings).unwrap();
    backend.boss.set_session_id(boss_id).unwrap();
    let persona = backend.boss.document().personas[0].id;
    let mut lead = backend
        .boss
        .prepare_employee(
            boss_id,
            Some(persona),
            "Lead".into(),
            None,
            false,
            waku_protocol::boss::EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    lead.permissions.summon_employees = true;
    let lead_id = lead.session_id;
    backend.boss.add_employee(lead).unwrap();
    let subordinate = backend
        .boss
        .prepare_employee(
            lead_id,
            Some(persona),
            "Assistant".into(),
            None,
            false,
            waku_protocol::boss::EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    let subordinate_id = subordinate.session_id;
    backend.boss.add_employee(subordinate).unwrap();
    let sibling = backend
        .boss
        .prepare_employee(
            boss_id,
            Some(persona),
            "Other team".into(),
            None,
            false,
            waku_protocol::boss::EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    let sibling_id = sibling.session_id;
    backend.boss.add_employee(sibling).unwrap();

    {
        let mut state = backend.task_state.lock();
        let project_id = state.sessions[0].project_id;
        for (id, prompt) in [
            (lead_id, "lead ran the zed audit"),
            (subordinate_id, "subordinate zed findings"),
            (sibling_id, "sibling zed notes"),
        ] {
            let mut session = AgentSession::new(project_id, ProviderKind::Codex);
            session.id = id;
            session.boss_managed = true;
            session.begin_turn(prompt);
            session.finish_active_turn(crate::model::TurnStatus::Completed);
            state.push_session(session);
        }
        let mut task = AgentSession::new(project_id, ProviderKind::Codex);
        task.begin_turn("plain task zed chatter");
        task.finish_active_turn(crate::model::TurnStatus::Completed);
        state.push_session(task);
        backend.task_store.save(&mut state).unwrap();
    }

    let search = |person: Option<&str>| -> AgentHistorySearchResult {
        match backend
            .agent_history_search(
                Some(lead_id),
                Uuid::nil(),
                "zed",
                None,
                person,
                None,
                None,
                None,
                None,
                0,
            )
            .unwrap()
        {
            ResponsePayload::AgentHistorySearch { result } => result,
            other => panic!("unexpected payload {other:?}"),
        }
    };

    let result = search(None);
    let mut found = result
        .hits
        .iter()
        .map(|hit| hit.task_id)
        .collect::<Vec<_>>();
    found.sort();
    let mut expected = vec![lead_id, subordinate_id];
    expected.sort();
    assert_eq!(found, expected);
    assert!(result.coverage.scope.contains("supervise"));
    // The boss chat, sibling employee, and plain task all passed the
    // filters but sit outside the grant — disclosed, not hidden.
    assert_eq!(result.coverage.excluded_by_access, 3);

    // A `--person` filter still cannot pull a sibling into reach.
    let sibling_name = backend
        .boss
        .document()
        .employees
        .iter()
        .find(|employee| employee.session_id == sibling_id)
        .unwrap()
        .identity
        .name
        .clone();
    let named = search(Some(&sibling_name));
    assert!(named.hits.is_empty());
    assert_eq!(named.coverage.excluded_by_access, 1);
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn boss_resource_management_rejects_task_credentials() {
    let root = std::env::temp_dir().join(format!("boss-resource-auth-{}", Uuid::new_v4()));
    let settings = DaemonSettingsStore::open(root.join("settings.json")).unwrap();
    let mut document = settings.get();
    document.boss_experiment_enabled = true;
    settings.replace(document).unwrap();
    let (backend, boss_id) = surface_test_backend(&root);
    backend.boss.set_session_id(boss_id).unwrap();
    let was_active = backend.boss.is_active();
    for operation in [
        BossOperation::ResourceStatus,
        BossOperation::ClearResourceLock {
            reservation_id: Uuid::new_v4(),
        },
    ] {
        let error = backend
            .handle_boss_operation(Some(boss_id), operation, &EventSink::detached())
            .unwrap_err();
        assert!(error.to_string().contains("only a human"));
    }
    assert_eq!(backend.boss.is_active(), was_active);
    drop(backend);
    std::fs::remove_dir_all(root).unwrap();
}

/// The app's History lookup rides `BossOperation::HistorySearch`: the
/// human searches with the boss's reach — archived and employee records
/// included — and a scoped agent cannot ride the operation at all, so
/// nothing widens past what `agentHistorySearch` already grants it.
#[test]
fn boss_operation_history_search_uses_boss_reach_for_the_human_only() {
    use waku_protocol::boss::{BossOperation, BossResult, EmployeeGoal};
    use waku_protocol::model::HistorySourceKind;
    let root = std::env::temp_dir().join(format!("waku-hist-op-{}", Uuid::new_v4()));
    let (backend, boss_id) = surface_test_backend(&root);
    backend.boss.set_session_id(boss_id).unwrap();
    let document = backend.boss.document();
    let boss_project = document.identity.id;
    let persona = document.personas[0].id;
    let project_id = backend.task_state.lock().sessions[0].project_id;
    drop(document);

    let employee = backend
        .boss
        .prepare_employee(
            boss_id,
            Some(persona),
            "Sync notes".into(),
            None,
            false,
            EmployeeGoal::Errand,
            None,
        )
        .unwrap();
    let employee_id = employee.session_id;
    backend.boss.add_employee(employee).unwrap();

    let task_id = {
        let mut state = backend.task_state.lock();
        let mut task = AgentSession::new(project_id, ProviderKind::Codex);
        task.begin_turn("plain task upstream highlights");
        task.push_message(
            waku_protocol::model::MessageRole::User,
            "collect the upstream highlights",
        );
        task.finish_active_turn(crate::model::TurnStatus::Completed);
        task.archived_at = Some(1);
        let task_id = task.id;
        state.push_session(task);
        let mut child = AgentSession::new(project_id, ProviderKind::Codex);
        child.id = employee_id;
        child.project_id = boss_project;
        child.boss_managed = true;
        child.begin_turn("report the sync notes");
        child.push_message(
            waku_protocol::model::MessageRole::Assistant,
            "the upstream highlights shipped",
        );
        child.finish_active_turn(crate::model::TurnStatus::Completed);
        state.push_session(child);
        backend.task_store.save(&mut state).unwrap();
        task_id
    };

    let events = EventSink::detached();
    let operation = |kind| BossOperation::HistorySearch {
        query: "highlights".into(),
        project: None,
        person: None,
        after: None,
        before: None,
        kind,
        limit: None,
        offset: 0,
    };

    // The human — `caller` `None` — searches with the boss's reach:
    // the archived task and the employee record both surface.
    let BossResult::HistorySearch { result } = backend
        .handle_boss_operation(None, operation(None), &events)
        .unwrap()
    else {
        panic!("history search returns the result")
    };
    assert!(result.coverage.includes_archived);
    assert_eq!(result.coverage.excluded_by_access, 0);
    let task_hit = result
        .hits
        .iter()
        .find(|hit| hit.task_id == task_id)
        .expect("the archived task is in the corpus");
    assert_eq!(task_hit.kind, HistorySourceKind::Task);
    assert!(task_hit.archived);
    assert!(
        result
            .hits
            .iter()
            .any(|hit| { hit.task_id == employee_id && hit.kind == HistorySourceKind::Employee })
    );

    // The boss principal rides the same operation with the same reach.
    let BossResult::HistorySearch { result: for_boss } = backend
        .handle_boss_operation(Some(boss_id), operation(None), &events)
        .unwrap()
    else {
        panic!("the boss's own search returns the result")
    };
    assert_eq!(for_boss.coverage.excluded_by_access, 0);
    assert!(for_boss.hits.iter().any(|hit| hit.task_id == task_id));

    // A kind filter narrows the corpus, not the scope statement.
    let BossResult::HistorySearch { result: employees } = backend
        .handle_boss_operation(None, operation(Some(HistorySourceKind::Employee)), &events)
        .unwrap()
    else {
        panic!("a kind-filtered search returns the result")
    };
    assert_eq!(employees.hits.len(), 1);
    assert_eq!(employees.hits[0].task_id, employee_id);

    // A scoped agent cannot ride the operation — its search surface is
    // `agentHistorySearch`; neither request revives or unarchives.
    assert!(
        backend
            .handle_boss_operation(Some(employee_id), operation(None), &events)
            .is_err(),
        "an employee cannot broaden its reach through the boss operation"
    );
    assert!(
        backend
            .handle_boss_operation(Some(task_id), operation(None), &events)
            .is_err(),
        "a plain task cannot ride the boss operation"
    );
    {
        let state = backend.task_state.lock();
        assert!(
            state
                .sessions
                .iter()
                .find(|session| session.id == task_id)
                .is_some_and(|session| session.archived_at.is_some()),
            "history search must not unarchive its sources"
        );
    }
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn chain_api_validates_every_step_before_acceptance_and_never_launches() {
    use waku_protocol::boss::{BossOperation, BossResult, PersonaPermissions};
    use waku_protocol::chains::{
        ChainDefinition, ChainOperation, ChainStatus, ChainStepDefinition, HandoffBoundary,
    };
    let root = std::env::temp_dir().join(format!("chain-api-{}", Uuid::new_v4()));
    let (backend, boss, _head) = chain_backend(&root);
    let project_id = backend.task_state.lock().projects[0].id;
    let outcome = backend
        .boss
        .create_outcome(
            Some(boss),
            "Investigate then verify",
            "Evidence is verified",
        )
        .unwrap();
    let step = ChainStepDefinition {
        project: None,
        purpose: Some(waku_protocol::boss::EmployeePurpose::Helping),
        title: "Investigate".into(),
        prompt: "Read-only investigation".into(),
        project_id,
        persona_id: None,
        provider: ProviderKind::Codex,
        model: "gpt-5.5".into(),
        reasoning_effort: None,
        service_tier: None,
        permissions: PersonaPermissions::default(),
        resources: Default::default(),
        workspace: AgentWorkspace::Local,
        base_revision: None,
        boundary: HandoffBoundary::ArtifactsReady,
        required_checks: vec![],
        required_artifacts: vec![],
        required_approvals: vec![],
        max_retries: 0,
        plan_id: None,
        item_id: None,
        successor_brief: "Verify the evidence".into(),
    };
    // Public JSON accepts only the additive tagged selector and UUID legacy form.
    let legacy = serde_json::to_value(&step).unwrap();
    assert!(legacy.get("project").is_none());
    for invalid in [
        serde_json::json!("project-memory-bucket"),
        serde_json::json!(null),
        serde_json::json!("00000000-0000-0000-0000-000000000000"),
    ] {
        let mut payload = legacy.clone();
        payload["projectId"] = invalid;
        assert!(serde_json::from_value::<ChainStepDefinition>(payload).is_err());
    }
    let catalog = backend.task_state.lock().projects.clone();
    for selector in [
        serde_json::json!({}),
        serde_json::json!({"name":"", "path":"/tmp"}),
        serde_json::json!({"path":"relative"}),
    ] {
        let mut payload = legacy.clone();
        payload.as_object_mut().unwrap().remove("projectId");
        payload["project"] = selector;
        let mut parsed: ChainStepDefinition = serde_json::from_value(payload).unwrap();
        assert_eq!(
            parsed.resolve_project(&catalog, 1).unwrap_err().code,
            waku_protocol::projects::ProjectSelectionErrorCode::ProjectSelectorInvalid
        );
    }
    let mut both = step.clone();
    both.project = Some(waku_protocol::chains::ChainProjectSelector {
        name: Some(catalog[0].name.clone()),
        ..Default::default()
    });
    assert!(both.resolve_project(&catalog, 0).is_err());
    let mut definition = ChainDefinition {
        outcome_id: outcome.id,
        finishes_outcome: false,
        steps: vec![step.clone(), step],
    };
    definition.steps[1].project_id = Uuid::new_v4();
    let request_id = Uuid::new_v4();
    let operation = |definition| BossOperation::Chain {
        action: ChainOperation::Create {
            request_id,
            definition,
        },
    };
    let BossResult::ProjectRejected { error } = backend
        .handle_boss_operation(
            Some(boss),
            operation(definition.clone()),
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("project rejection expected")
    };
    assert_eq!(error.step, Some(2));
    assert_eq!(
        error.code,
        waku_protocol::projects::ProjectSelectionErrorCode::ProjectUnknown
    );
    assert!(backend.boss.document().chains.is_empty());
    assert!(backend.boss.document().employees.is_empty());
    let project = backend.task_state.lock().projects[0].clone();
    definition.steps[0].project_id = Uuid::nil();
    definition.steps[0].project = Some(waku_protocol::chains::ChainProjectSelector {
        name: Some(project.name.to_ascii_uppercase()),
        ..Default::default()
    });
    definition.steps[1].project_id = Uuid::nil();
    definition.steps[1].project = Some(waku_protocol::chains::ChainProjectSelector {
        path: Some(format!("{}/./", project.path.display())),
        ..Default::default()
    });
    let mut duplicate = project.clone();
    duplicate.id = Uuid::new_v4();
    backend.task_state.lock().projects.push(duplicate);
    let BossResult::ProjectRejected { error } = backend
        .handle_boss_operation(
            Some(boss),
            operation(definition.clone()),
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("ambiguity expected")
    };
    assert_eq!(
        error.code,
        waku_protocol::projects::ProjectSelectionErrorCode::ProjectAmbiguous
    );
    assert_eq!(error.candidates.len(), 2);
    assert!(backend.boss.document().chains.is_empty());
    assert!(backend.boss.document().employees.is_empty());
    backend.task_state.lock().projects.pop();
    // The same request ID remains available after both preflight failures.

    let BossResult::Project {
        project: discovered,
    } = backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Projects {
                action: waku_protocol::projects::ProjectOperation::Resolve {
                    selector: waku_protocol::projects::ProjectSelector::Kinded(
                        waku_protocol::projects::ProjectSelectorFields {
                            name: Some(project.name.clone()),
                            ..Default::default()
                        },
                    ),
                },
            },
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("canonical discovery expected")
    };
    assert_eq!(discovered.id, project_id);
    // Boss scripts reach the same authoritative acceptance path, including selector intake.
    let script = format!(
        "op({})",
        serde_json::to_string(&operation(definition.clone()))
            .unwrap()
            .replace('{', "#{")
            .replace(":null", ":()")
    );
    assert!(matches!(
        backend
            .handle_boss_operation(
                Some(boss),
                BossOperation::Eval { script },
                &EventSink::detached()
            )
            .unwrap(),
        BossResult::Eval { .. }
    ));
    let BossResult::State { state } = backend
        .handle_boss_operation(
            Some(boss),
            operation(definition.clone()),
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("chain state expected")
    };
    assert_eq!(state.chains.len(), 1);
    // Admission is real now: the first step's ticket queued behind
    // capacity, its attempt bound to a durable employee — and it stays
    // there because no scheduler pass launches it in this test.
    assert_eq!(state.chains[0].status, ChainStatus::Queued);
    assert!(state.chains[0].steps[0].attempts[0].employee_id.is_some());
    assert!(state.chains[0].steps[1].attempts.is_empty());
    assert_eq!(state.employees.len(), 1);
    let accepted = state.chains[0].id;
    for step in &state.chains[0].steps {
        assert_eq!(step.definition.project_id, project_id);
        assert!(step.definition.project.is_none());
        assert_eq!(step.project_metadata.as_ref().unwrap().id, project_id);
    }
    let stored: waku_protocol::chains::EmployeeChain =
        serde_json::from_value(serde_json::to_value(&state.chains[0]).unwrap()).unwrap();
    assert!(stored.request.steps[0].project.is_some());
    assert_eq!(stored.steps[0].definition.project_id, project_id);
    // Pause, then reject an invalid replacement atomically; stale revisions win over resolution.
    backend
        .boss
        .chain_operation(
            Some(boss),
            ChainOperation::Control {
                chain_id: accepted,
                expected_revision: state.chains[0].revision,
                control: waku_protocol::chains::ChainControl::Pause,
                source_revision: None,
            },
        )
        .unwrap();
    backend.drive_chains();
    let paused = backend.boss.document().chains[0].clone();
    assert_eq!(paused.status, ChainStatus::Paused);
    let mut replacement = definition.steps[1].clone();
    replacement.project = Some(waku_protocol::chains::ChainProjectSelector {
        name: Some("unregistered".into()),
        ..Default::default()
    });
    let revise = |replacement, revision| BossOperation::Chain {
        action: ChainOperation::Revise {
            chain_id: accepted,
            expected_revision: revision,
            expected_definition_version: paused.definition_version,
            step: 1,
            definition: replacement,
        },
    };
    let error = backend
        .handle_boss_operation(
            Some(boss),
            revise(replacement.clone(), paused.revision + 1),
            &EventSink::detached(),
        )
        .unwrap_err();
    assert!(error.to_string().contains("stale chain"));
    assert!(matches!(
        backend
            .handle_boss_operation(
                Some(boss),
                revise(replacement, paused.revision),
                &EventSink::detached()
            )
            .unwrap(),
        BossResult::ProjectRejected { .. }
    ));
    assert_eq!(
        backend.boss.document().chains[0].definition_version,
        paused.definition_version
    );
    backend
        .handle_boss_operation(
            Some(boss),
            revise(definition.steps[1].clone(), paused.revision),
            &EventSink::detached(),
        )
        .unwrap();
    assert_eq!(
        backend.boss.document().chains[0].steps[1]
            .definition
            .project_id,
        project_id
    );
    // Replacing a selector by its equivalent UUID is still changed-definition reuse.
    let mut changed = definition.clone();
    changed.steps[0].project = None;
    changed.steps[0].project_id = project_id;
    assert!(
        backend
            .handle_boss_operation(Some(boss), operation(changed), &EventSink::detached())
            .unwrap_err()
            .to_string()
            .contains("conflicting chain request")
    );
    backend.task_state.lock().projects[0].name = "renamed".into();
    backend
        .handle_boss_operation(
            Some(boss),
            operation(definition.clone()),
            &EventSink::detached(),
        )
        .unwrap();

    // A repeated accepted request remains queryable even after project access disappears.
    backend.task_state.lock().projects.clear();
    let BossResult::State { state } = backend
        .handle_boss_operation(Some(boss), operation(definition), &EventSink::detached())
        .unwrap()
    else {
        panic!("chain state expected")
    };
    assert_eq!(state.chains.len(), 1);
    assert_eq!(state.chains[0].id, accepted);
    assert_eq!(state.employees.len(), 1);
    assert!(state.chains[0].steps[0].project_metadata.is_none());
    // Re-registration at the same root cannot change accepted bindings.
    let mut replacement = project;
    replacement.id = Uuid::new_v4();
    backend.task_state.lock().projects.push(replacement);
    assert_eq!(
        backend.boss.document().chains[0].steps[0]
            .definition
            .project_id,
        project_id
    );
    remove_tree(root);
}

#[test]
fn chain_queued_dispatch_never_rebinds_to_an_equivalent_registration() {
    let root = std::env::temp_dir().join(format!("chain-project-binding-{}", Uuid::new_v4()));
    let (backend, boss, head) = chain_backend(&root);
    let mut selected = backend.task_state.lock().projects[0].clone();
    selected.id = Uuid::new_v4();
    selected.name = "Explicit duplicate root".into();
    backend.task_state.lock().projects.push(selected.clone());
    let outcome = backend
        .boss
        .create_outcome(Some(boss), "Inspect", "Evidence")
        .unwrap();
    let persona = backend.boss.document().personas[0].id;
    let mut definition = chain_test_definition(selected.id, outcome.id, persona, 0, head);
    definition.finishes_outcome = false;
    backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Chain {
                action: ChainOperation::Create {
                    request_id: Uuid::new_v4(),
                    definition,
                },
            },
            &EventSink::detached(),
        )
        .unwrap();
    let employee = backend.boss.document().employees[0].clone();
    assert_eq!(
        backend
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|session| session.id == employee.session_id)
            .unwrap()
            .project_id,
        selected.id
    );
    // Simulate a restart without its memory-only shell, then remove the bound row.
    // Another registration still has the identical path and must never replace it.
    {
        let mut state = backend.task_state.lock();
        state
            .sessions
            .retain(|session| session.id != employee.session_id);
        state.projects.retain(|project| project.id != selected.id);
    }
    backend.run_summon_scheduler();
    let document = backend.boss.document();
    let chain = &document.chains[0];
    assert_eq!(chain.status, ChainStatus::Paused);
    assert!(
        chain
            .reason
            .as_deref()
            .unwrap()
            .contains("project_unavailable")
    );
    assert!(
        chain
            .reason
            .as_deref()
            .unwrap()
            .contains(&selected.id.to_string())
    );
    assert!(
        chain.steps[0].attempts[0]
            .sealed
            .as_ref()
            .unwrap()
            .terminal_message
            .contains("project_unavailable")
    );
    assert_eq!(chain.steps[0].definition.project_id, selected.id);
    assert!(document.employees[0].expired());
    assert_eq!(backend.task_state.lock().projects.len(), 1);
    assert!(
        !backend
            .task_state
            .lock()
            .sessions
            .iter()
            .any(|session| session.id == employee.session_id)
    );
    remove_tree(root);
}

fn chain_backend(root: &Path) -> (WakuBackend, Uuid, String) {
    let (mut backend, boss) = summon_test_backend(root);
    // Chain admission wakes the summon scheduler — holding the wake lets
    // each test drive every boundary deterministically instead of racing
    // a background dispatch.
    backend
        .summon_scheduler_started
        .store(true, std::sync::atomic::Ordering::SeqCst);
    // A captured control driver stands in for every provider launch so
    // chain dispatch reaches Working without a real CLI.
    backend.set_daemon_address("http://127.0.0.1:1".into());
    backend.runtime_test_cli = Some("/usr/bin/true".into());
    backend.runtime_test_start = Some(Arc::new(|_, _, _| {
        Ok(DriverHandle::from_control(Arc::new(
            CaptureDriver::default(),
        )))
    }));
    let mut daemon_settings = backend.settings.get();
    for provider in [ProviderKind::Claude, ProviderKind::Codex] {
        daemon_settings
            .provider_binary_overrides
            .insert(provider, stub_binary(&root, "provider-stub"));
    }
    backend.settings.replace(daemon_settings).unwrap();
    // Step bases must resolve — give the fixture repo one real commit.
    let repo = backend.task_state.lock().projects[0].path.clone();
    let git = |args: &[&str]| {
        let output = crate::command_env::search_path_command("git")
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?} failed");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    };
    git(&["init", "--quiet", "-b", "main"]);
    git(&["config", "user.name", "Goddard Tests"]);
    git(&["config", "user.email", "waku@example.com"]);
    std::fs::write(repo.join("README.md"), "base\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "--quiet", "-m", "initial"]);
    let head = git(&["rev-parse", "HEAD"]);
    (backend, boss, head)
}

fn chain_test_definition(
    project: Uuid,
    outcome: Uuid,
    persona: Uuid,
    retries: u32,
    base: String,
) -> ChainDefinition {
    ChainDefinition {
        outcome_id: outcome,
        finishes_outcome: true,
        steps: vec![
            ChainStepDefinition {
                project: None,
                purpose: Some(waku_protocol::boss::EmployeePurpose::Helping),
                project_id: project,
                title: "investigate".into(),
                prompt: "find the root cause".into(),
                persona_id: Some(persona),
                provider: ProviderKind::Codex,
                model: "gpt-5.5".into(),
                reasoning_effort: None,
                service_tier: None,
                permissions: waku_protocol::boss::PersonaPermissions::default(),
                resources: waku_protocol::resources::ResourceSet::default(),
                workspace: waku_protocol::AgentWorkspace::Worktree,
                base_revision: Some(waku_protocol::chains::ChainBaseSource::Bare(base.clone())),
                boundary: HandoffBoundary::ArtifactsReady,
                required_checks: Vec::new(),
                required_artifacts: Vec::new(),
                required_approvals: Vec::new(),
                max_retries: retries,
                successor_brief: "the root cause you found".into(),
                plan_id: None,
                item_id: None,
            },
            ChainStepDefinition {
                project: None,
                purpose: Some(waku_protocol::boss::EmployeePurpose::Helping),
                project_id: project,
                title: "verify".into(),
                prompt: "verify the fix".into(),
                persona_id: Some(persona),
                provider: ProviderKind::Codex,
                model: "gpt-5.5".into(),
                reasoning_effort: None,
                service_tier: None,
                permissions: waku_protocol::boss::PersonaPermissions::default(),
                resources: waku_protocol::resources::ResourceSet::default(),
                workspace: waku_protocol::AgentWorkspace::Local,
                base_revision: None,
                boundary: HandoffBoundary::ArtifactsReady,
                required_checks: Vec::new(),
                required_artifacts: Vec::new(),
                required_approvals: Vec::new(),
                max_retries: 0,
                successor_brief: String::new(),
                plan_id: None,
                item_id: None,
            },
        ],
    }
}

fn chain_result_op(
    chain_id: Uuid,
    attempt: &waku_protocol::chains::ChainAttempt,
    disposition: ResultDisposition,
) -> BossOperation {
    use waku_protocol::chains::{ChainCheck, CheckStatus};
    BossOperation::Chain {
        action: ChainOperation::RecordResult {
            chain_id,
            attempt_id: attempt.id,
            definition_version: attempt.definition_version,
            result: ChainResult {
                disposition,
                checks: vec![ChainCheck {
                    name: "checks pass".into(),
                    status: CheckStatus::Pass,
                    evidence: "ok".into(),
                }],
                artifacts: Vec::new(),
                code: None,
                limitations: Vec::new(),
            },
        },
    }
}

fn chain_control_op(
    chain_id: Uuid,
    revision: u64,
    control: ChainControl,
    source_revision: Option<waku_protocol::chains::ChainBaseSource>,
) -> BossOperation {
    BossOperation::Chain {
        action: ChainOperation::Control {
            chain_id,
            expected_revision: revision,
            control,
            source_revision,
        },
    }
}

fn write_employee_final(backend: &WakuBackend, session_id: Uuid, message: &str) {
    let mut state = backend.task_state.lock();
    let index = state
        .sessions
        .iter()
        .position(|session| session.id == session_id)
        .unwrap();
    backend
        .task_store
        .hydrate(&mut state.sessions[index])
        .unwrap();
    state.sessions[index]
        .messages
        .push(crate::model::Message::new(
            crate::model::MessageRole::Assistant,
            message,
        ));
    state.mark_session_dirty(session_id);
    backend.task_store.save(&mut state).unwrap();
}

/// Supervisor-facing chain traffic — parked reports and transcript rows
/// whose content names a chain.
fn chain_reports(backend: &WakuBackend, session_id: Uuid) -> Vec<String> {
    let mut state = backend.task_state.lock();
    let session = state
        .sessions
        .iter_mut()
        .find(|session| session.id == session_id)
        .unwrap();
    backend.task_store.hydrate(session).unwrap();
    session
        .queued_messages
        .iter()
        .map(|queued| queued.content.clone())
        .chain(
            session
                .messages
                .iter()
                .map(|message| message.content.clone()),
        )
        .filter(|content| content.contains("Employee chain"))
        .collect()
}

fn reopen_backend(root: &Path) -> WakuBackend {
    let mut backend = WakuBackend::new(
        DaemonSettingsStore::open(root.join("settings.json")).unwrap(),
        StateStore::daemon(root.join("app.db")),
    )
    .unwrap();
    backend
        .summon_scheduler_started
        .store(true, std::sync::atomic::Ordering::SeqCst);
    backend.set_daemon_address("http://127.0.0.1:1".into());
    backend.runtime_test_cli = Some("/usr/bin/true".into());
    backend.runtime_test_start = Some(Arc::new(|_, _, _| {
        Ok(DriverHandle::from_control(Arc::new(
            CaptureDriver::default(),
        )))
    }));
    let mut daemon_settings = backend.settings.get();
    for provider in [ProviderKind::Claude, ProviderKind::Codex] {
        daemon_settings
            .provider_binary_overrides
            .insert(provider, stub_binary(&root, "provider-stub"));
    }
    backend.settings.replace(daemon_settings).unwrap();
    backend
}

#[test]
fn boss_submission_rejects_legacy_employee_kinds() {
    use waku_protocol::boss::BossOperation;

    let root = std::env::temp_dir().join(format!("waku-legacy-summon-{}", Uuid::new_v4()));
    let (backend, boss) = summon_test_backend(&root);
    for goal in [None, Some("errand"), Some("goal")] {
        let mut request = serde_json::json!({
            "type": "summon", "jobTitle": "Legacy job", "prompt": "Do work", "project": root,
        });
        if let Some(goal) = goal {
            request["workGoal"] = goal.into();
        }
        let operation: BossOperation = serde_json::from_value(request).unwrap();
        let error = backend
            .submit_boss_operation(Some(boss), operation, &EventSink::detached())
            .unwrap_err();
        assert!(error.to_string().contains("Use boss assist or boss act."));
    }
    let script =
        r#"op(#{type:"summon", jobTitle:"Legacy job", prompt:"Do work", project:"/repo"})"#;
    let error = backend
        .submit_boss_operation(
            Some(boss),
            BossOperation::Eval {
                script: script.into(),
            },
            &EventSink::detached(),
        )
        .unwrap_err();
    assert!(error.to_string().contains("Use boss assist or boss act."));
    assert!(backend.boss.document().employees.is_empty());
    remove_tree(root);
}

#[test]
fn assistant_answers_the_originating_prompt_without_opening_a_boss_turn() {
    use crate::model::{MessageRole, TranscriptNotice};
    use waku_protocol::boss::{BossOperation, BossResult, EmployeeGoal, EmployeeSettle};

    let root = std::env::temp_dir().join(format!("waku-assistant-answer-{}", Uuid::new_v4()));
    let (backend, boss, _) = chain_backend(&root);
    assert_eq!(rotation_boss(&backend), boss);
    let prompt_id = {
        let mut state = backend.task_state.lock();
        let session = state.session_mut(boss).unwrap();
        backend.task_store.hydrate(session).unwrap();
        session.begin_turn("Can I see tasks across all projects?");
        let id = session.messages.last().unwrap().id;
        state.mark_session_dirty(boss);
        backend.task_store.save(&mut state).unwrap();
        id
    };
    backend
        .summon_scheduler_started
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let mut operation = summon_op(
        &backend,
        &root,
        "Answer the question",
        ProviderKind::Codex,
        Some("gpt-5.5"),
    );
    let BossOperation::Summon { work_goal, .. } = &mut operation else {
        unreachable!()
    };
    *work_goal = EmployeeGoal::Assistant;
    let BossResult::Summoned {
        session_id: assistant,
        ..
    } = backend
        .submit_boss_operation(Some(boss), operation, &EventSink::detached())
        .unwrap()
    else {
        panic!("expected an Assistant")
    };

    let newer_turn = {
        let mut state = backend.task_state.lock();
        let session = state.session_mut(boss).unwrap();
        session.finish_active_turn(crate::model::TurnStatus::Completed);
        let turn = session.begin_turn("Restore my project filter.");
        state.mark_session_dirty(boss);
        backend.task_store.save(&mut state).unwrap();
        turn
    };
    write_employee_final(&backend, assistant, "Yes. Select **All projects**.");
    backend
        .finish_boss_employee(assistant, false, EmployeeSettle::TurnFinished)
        .unwrap();
    {
        let mut state = backend.task_state.lock();
        let session = state.session_mut(boss).unwrap();
        backend.task_store.hydrate(session).unwrap();
        let reply = session.messages.last().unwrap();
        assert_eq!(reply.role, MessageRole::Assistant);
        assert_eq!(reply.content, "Yes. Select **All projects**.");
        assert!(
            matches!(&reply.notice, Some(TranscriptNotice::BossAnswer { prompt, .. }) if *prompt == prompt_id)
        );
        assert_eq!(reply.turn_id, None);
        assert_eq!(session.active_turn_id(), Some(newer_turn));
        assert!(session.queued_messages.is_empty());
    }
    remove_tree(root);
}

#[test]
fn chains_execute_in_order_sealing_handoffs_quietly() {
    let root = std::env::temp_dir().join(format!("waku-chain-order-{}", Uuid::new_v4()));
    let (backend, boss, head) = chain_backend(&root);
    assert_eq!(rotation_boss(&backend), boss);
    let project = backend.task_state.lock().projects[0].id;
    let personas = backend.boss.document().personas.clone();
    let outcome = backend
        .boss
        .create_outcome(Some(boss), "Investigate then verify", "Evidence verified")
        .unwrap();
    let definition = chain_test_definition(project, outcome.id, personas[0].id, 0, head.clone());
    let BossResult::State { state } = backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Chain {
                action: ChainOperation::Create {
                    request_id: Uuid::new_v4(),
                    definition,
                },
            },
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("chain state expected")
    };
    // Creation admitted the first step — a real employee, durable binding.
    let chain_id = state.chains[0].id;
    let first = state.employees[0].clone();
    assert_eq!(
        first.purpose,
        Some(waku_protocol::boss::EmployeePurpose::Helping)
    );
    assert_eq!(
        first.assignment_kind,
        waku_protocol::boss::PlanAssignmentKind::Implementation
    );
    assert_eq!(
        Some(first.session_id),
        state.chains[0].steps[0].attempts[0].employee_id
    );
    assert_eq!(state.chains[0].status, ChainStatus::Queued);
    // Re-drive replays the same dispatch identity — no duplicate employee.
    backend.drive_chains();
    assert_eq!(backend.boss.document().employees.len(), 1);
    // Dispatch lands through the normal queue: the attempt records
    // Starting then Working with the workspace's real revision.
    backend.run_summon_scheduler();
    let entry = backend.boss.employee(first.session_id).unwrap();
    assert_eq!(
        entry.lifecycle(),
        waku_protocol::boss::EmployeeLifecycle::Working,
        "blocker: {:?}",
        entry.blocker
    );
    let attempt0 = backend.boss.document().chains[0].steps[0].attempts[0].clone();
    assert_eq!(attempt0.status, StepStatus::Working);

    // Step one finishes: the exact terminal message seals, the successor
    // admits, and the supervisor hears nothing about it.
    backend
        .handle_boss_operation(
            Some(first.session_id),
            chain_result_op(chain_id, &attempt0, ResultDisposition::Success),
            &EventSink::detached(),
        )
        .unwrap();
    write_employee_final(
        &backend,
        first.session_id,
        "root cause found — fix lands next",
    );
    backend
        .finish_boss_employee(
            first.session_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    let document = backend.boss.document();
    let chain = &document.chains[0];
    assert_eq!(chain.current_step, 1);
    assert_eq!(chain.steps[0].status, StepStatus::Succeeded);
    let sealed = chain.steps[0].attempts[0].sealed.as_ref().unwrap();
    assert!(sealed.accepted);
    assert_eq!(sealed.terminal_message, "root cause found — fix lands next");
    assert_eq!(sealed.successor_step, Some(1));
    assert!(chain_reports(&backend, boss).is_empty(), "quiet handoff");
    // The successor's prompt carries the sealed handoff and its own brief.
    let second = document
        .employees
        .iter()
        .find(|employee| employee.session_id != first.session_id)
        .unwrap()
        .clone();
    let attempt1 = chain.steps[1].attempts[0].clone();
    assert_eq!(Some(second.session_id), attempt1.employee_id);
    let control = &document.employee_prompt_controls[&first.session_id];
    assert!(control.reason.as_deref().unwrap().contains("replaced"));
    assert_eq!(control.successor_id, Some(second.session_id));
    let before = serde_json::to_value(&document.chains[0]).unwrap();
    let error = backend
        .employee_composer_prompt(
            first.session_id,
            Uuid::new_v4(),
            "do more work".into(),
            AgentPromptDelivery::Queue,
            &EventSink::detached(),
        )
        .unwrap_err();
    assert!(error.to_string().contains("replaced"));
    assert!(backend.resume_employee(first.session_id, None).is_err());
    assert_eq!(
        serde_json::to_value(&backend.boss.document().chains[0]).unwrap(),
        before
    );
    let prompt = &second.ticket.as_ref().unwrap().prompt;
    assert!(prompt.contains("root cause found — fix lands next"));
    assert!(prompt.contains("the root cause you found"));
    assert!(prompt.contains(&attempt1.id.to_string()));
    backend.run_summon_scheduler();

    // The final step closes the outcome and publishes one quiet transcript event.
    backend
        .handle_boss_operation(
            Some(second.session_id),
            chain_result_op(chain_id, &attempt1, ResultDisposition::Success),
            &EventSink::detached(),
        )
        .unwrap();
    write_employee_final(&backend, second.session_id, "all verified");
    backend
        .finish_boss_employee(
            second.session_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    let document = backend.boss.document();
    let chain = document.chains[0].clone();
    assert_eq!(chain.status, ChainStatus::Completed);
    // The finisher reservation closed the outcome — recorded, not rerun.
    let outcome = document
        .outcomes
        .iter()
        .find(|entry| entry.id == outcome.id);
    assert_eq!(
        outcome.map(|outcome| outcome.state),
        Some(waku_protocol::boss::OutcomeState::Completed)
    );
    let completion_count = |backend: &WakuBackend, session_id| {
        let mut state = backend.task_state.lock();
        let session = state.session_mut(session_id).unwrap();
        backend.task_store.hydrate(session).unwrap();
        session
            .messages
            .iter()
            .filter(|message| {
                message.id == chain_id
                    && matches!(
                        message.notice,
                        Some(crate::model::TranscriptNotice::BossOutcomeCompleted { .. })
                    )
            })
            .count()
    };
    assert_eq!(completion_count(&backend, boss), 1);
    assert!(chain_reports(&backend, boss).is_empty());
    backend.drive_chains();
    assert_eq!(completion_count(&backend, boss), 1, "redelivery dedupes");
    let BossResult::Session { session: fresh, .. } = backend
        .handle_boss_operation(None, BossOperation::Clear, &EventSink::detached())
        .unwrap()
    else {
        panic!("fresh Boss chat expected")
    };
    backend.drive_chains();
    assert_eq!(
        completion_count(&backend, fresh.id),
        0,
        "clear consumes old events"
    );
    drop(backend);
    let backend = reopen_backend(&root);
    backend.drive_chains();
    assert_eq!(
        completion_count(&backend, fresh.id),
        0,
        "receipts survive restart"
    );
    remove_tree(root);
}

#[test]
fn chain_successor_launch_error_reconciles_only_effect_free_attempts() {
    use waku_boss::chains::ChainObservation;
    use waku_protocol::chains::ChainTerminal;

    for bound_workspace in [false, true] {
        let root =
            std::env::temp_dir().join(format!("waku-chain-successor-fail-{}", Uuid::new_v4()));
        let (backend, boss, head) = chain_backend(&root);
        let project = backend.task_state.lock().projects[0].clone();
        let persona = backend.boss.document().personas[0].id;
        let outcome = backend
            .boss
            .create_outcome(Some(boss), "Retry successor", "verified")
            .unwrap();
        let mut definition =
            chain_test_definition(project.id, outcome.id, persona, 1, head.clone());
        definition.steps[0].boundary = HandoffBoundary::Landed;
        let mut settings = backend.settings.get();
        settings.qa_branch = "main".into();
        backend.settings.replace(settings).unwrap();
        definition.steps[1].workspace = waku_protocol::AgentWorkspace::Worktree;
        definition.steps[1].max_retries = 1;
        let chain = backend
            .boss
            .chain_operation(
                Some(boss),
                ChainOperation::Create {
                    request_id: Uuid::new_v4(),
                    definition,
                },
            )
            .unwrap();
        let first = &chain.steps[0].attempts[0];
        for observation in [
            ChainObservation::Admitted {
                employee_id: Uuid::new_v4(),
            },
            ChainObservation::Terminal {
                terminal: ChainTerminal {
                    disposition: ResultDisposition::Success,
                    message: "first step complete".into(),
                },
            },
            ChainObservation::Released {
                execution: true,
                workspace: true,
            },
        ] {
            backend
                .boss
                .observe_chain(
                    chain.id,
                    first.id,
                    first.definition_version,
                    Uuid::new_v4(),
                    observation,
                )
                .unwrap();
        }
        let BossOperation::Chain { mut action } =
            chain_result_op(chain.id, first, ResultDisposition::Success)
        else {
            unreachable!()
        };
        if let ChainOperation::RecordResult { result, .. } = &mut action {
            result.code = Some(waku_protocol::chains::ChainCodeEvidence {
                workspace: project.path.display().to_string(),
                source_revision: head.clone(),
                committed_revision: Some(head.clone()),
                landed_revision: Some(head.clone()),
                qa_branch: Some("main".into()),
                submission_id: None,
            });
        }
        backend.boss.chain_operation(Some(boss), action).unwrap();
        let verification = backend
            .verify_chain_handoff(chain.id, first.id, first.definition_version)
            .unwrap();
        backend
            .boss
            .seal_chain_handoff(chain.id, first.id, first.definition_version, &verification)
            .unwrap();
        let chain = backend.boss.document().chains[0].clone();
        assert_eq!(chain.current_step, 1);
        let attempt = &chain.steps[1].attempts[0];
        assert!(attempt.starting_revision.is_none());
        assert!(chain.steps[1].definition.base_revision.is_none());

        if bound_workspace {
            std::fs::write(
                project.path.join("unreconciled.txt"),
                "uncommitted employee effect",
            )
            .unwrap();
            // An employee may have touched a workspace before Working was
            // observed; absence of a revision alone cannot prove no effects.
            backend
                .boss
                .observe_chain(
                    chain.id,
                    attempt.id,
                    attempt.definition_version,
                    Uuid::new_v4(),
                    ChainObservation::Admitted {
                        employee_id: Uuid::new_v4(),
                    },
                )
                .unwrap();
            for observation in [
                ChainObservation::LaunchError {
                    reason: "launch failed after admission".into(),
                },
                ChainObservation::Released {
                    execution: true,
                    workspace: true,
                },
            ] {
                backend
                    .boss
                    .observe_chain(
                        chain.id,
                        attempt.id,
                        attempt.definition_version,
                        Uuid::new_v4(),
                        observation,
                    )
                    .unwrap();
            }
            let verification = backend
                .verify_chain_handoff(chain.id, attempt.id, attempt.definition_version)
                .unwrap();
            backend
                .boss
                .seal_chain_handoff(
                    chain.id,
                    attempt.id,
                    attempt.definition_version,
                    &verification,
                )
                .unwrap();
        } else {
            // A real daemon admission failure at step 1. HEAD is unavailable
            // at sealing; repairing the project must reconcile the old seal.
            let parked = root.join("parked-repo");
            std::fs::rename(&project.path, &parked).unwrap();
            backend.drive_chains();
            let failed = backend.boss.document().chains[0].clone();
            assert_eq!(failed.status, ChainStatus::Paused);
            assert!(failed.steps[1].attempts[0].sealed.is_some());
            assert!(failed.steps[1].attempts[0].employee_id.is_none());
            assert!(
                failed.steps[1].attempts[0]
                    .reconciled_retry_revision
                    .is_none()
            );
            std::fs::rename(&parked, &project.path).unwrap();
        }
        backend.drive_chains();
        backend.drive_chains();
        let chain = backend.boss.document().chains[0].clone();
        let failed = &chain.steps[1].attempts[0];
        assert_eq!(
            chain
                .history
                .iter()
                .filter(|entry| entry.event == "prior effects reconciled")
                .count(),
            usize::from(!bound_workspace)
        );
        let result = backend.handle_boss_operation(
            Some(boss),
            chain_control_op(
                chain.id,
                chain.revision,
                ChainControl::Retry,
                Some(waku_protocol::chains::ChainBaseSource::Bare(head.clone())),
            ),
            &EventSink::detached(),
        );
        if bound_workspace {
            assert!(failed.reconciled_retry_revision.is_none());
            assert_eq!(
                std::fs::read_to_string(project.path.join("unreconciled.txt")).unwrap(),
                "uncommitted employee effect"
            );
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("uncertain prior effects must be reconciled before retry")
            );
        } else {
            assert_eq!(
                failed.reconciled_retry_revision.as_deref(),
                Some(head.as_str())
            );
            result.unwrap();
            backend.run_summon_scheduler();
            let retried = backend.boss.document().chains[0].clone();
            assert_eq!(retried.steps[1].attempts.len(), 2);
            assert_eq!(retried.steps[1].attempts[1].status, StepStatus::Working);
            assert_eq!(
                retried.steps[1].attempts[1].starting_revision.as_deref(),
                Some(head.as_str())
            );
        }
        remove_tree(root);
    }
}

#[test]
fn chain_local_artifact_retry_binds_and_dispatches_at_current_source() {
    use waku_protocol::chains::ChainBaseSource;
    for drift in [false, true] {
        let root = std::env::temp_dir().join(format!("waku-chain-local-retry-{}", Uuid::new_v4()));
        let (backend, boss, head) = chain_backend(&root);
        let project = backend.task_state.lock().projects[0].clone();
        let outcome = backend
            .boss
            .create_outcome(Some(boss), "Local retry", "Evidence verified")
            .unwrap();
        let mut definition = chain_test_definition(
            project.id,
            outcome.id,
            backend.boss.document().personas[0].id,
            1,
            head,
        );
        definition.steps[0].workspace = waku_protocol::AgentWorkspace::Local;
        definition.steps[0].base_revision = Some(ChainBaseSource::Bare("main".into()));
        let checks = vec![
            "P4 plan exit criteria",
            "P4 scoped verification and evidence limits",
            "Completed implementation units committed",
            "checkout and unrelated work preserved",
        ];
        definition.steps[0].required_checks = checks.iter().map(|s| (*s).into()).collect();
        definition.steps[0].required_artifacts =
            vec!["P4 phase evidence and successor handoff".into()];
        backend
            .handle_boss_operation(
                Some(boss),
                BossOperation::Chain {
                    action: ChainOperation::Create {
                        request_id: Uuid::new_v4(),
                        definition: definition.clone(),
                    },
                },
                &EventSink::detached(),
            )
            .unwrap();
        backend.run_summon_scheduler();
        let first = backend.boss.document().chains[0].steps[0].attempts[0]
            .employee_id
            .unwrap();
        backend
            .finish_boss_employee(
                first,
                false,
                waku_protocol::boss::EmployeeSettle::ProcessExited { mid_turn: true },
            )
            .unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .args(args)
                .current_dir(&project.path)
                .output()
                .unwrap();
            assert!(output.status.success());
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        std::fs::write(project.path.join("repair.txt"), "repair").unwrap();
        git(&["add", "repair.txt"]);
        git(&["commit", "-m", "repair"]);
        let repaired = git(&["rev-parse", "HEAD"]);
        std::fs::write(project.path.join("foreign.txt"), "keep").unwrap();
        let chain = backend.boss.document().chains[0].clone();
        let prior = chain.steps[0].attempts[0].clone();
        backend
            .handle_boss_operation(
                Some(boss),
                chain_control_op(
                    chain.id,
                    chain.revision,
                    ChainControl::Retry,
                    Some(ChainBaseSource::Bare(repaired.clone())),
                ),
                &EventSink::detached(),
            )
            .unwrap();
        let chain = backend.boss.document().chains[0].clone();
        let retry = chain.steps[0].attempts[1].clone();
        let employee = retry.employee_id.expect("real retry binding");
        assert_ne!(employee, first);
        assert_ne!(retry.dispatch_id, prior.dispatch_id);
        if drift {
            std::fs::write(project.path.join("drift.txt"), "drift").unwrap();
            git(&["add", "drift.txt"]);
            git(&["commit", "-m", "source drift while queued"]);
            backend.run_summon_scheduler();
            let chain = backend.boss.document().chains[0].clone();
            assert_eq!(chain.status, ChainStatus::Paused);
            assert!(chain.steps[0].attempts[1].workspace.is_none());
            assert!(!backend.sessions.lock().contains_key(&employee));
            assert!(
                chain.steps[0].attempts[1]
                    .terminal
                    .as_ref()
                    .unwrap()
                    .message
                    .contains("current project HEAD")
            );
            remove_tree(root);
            continue;
        }
        backend.run_summon_scheduler();
        let chain = backend.boss.document().chains[0].clone();
        assert_eq!(chain.steps[0].attempts[1].status, StepStatus::Working);
        assert_eq!(
            chain.steps[0].attempts[1].starting_revision,
            Some(repaired.clone())
        );
        assert_eq!(
            chain.steps[0].attempts[1].workspace.as_deref(),
            Some(project.path.to_str().unwrap())
        );
        assert_eq!(
            serde_json::to_value(&chain.steps[0].definition).unwrap(),
            serde_json::to_value(&definition.steps[0]).unwrap()
        );
        assert_eq!(
            serde_json::to_value(&chain.steps[0].attempts[0].sealed).unwrap(),
            serde_json::to_value(&prior.sealed).unwrap()
        );
        assert_eq!(git(&["rev-parse", "HEAD"]), repaired);
        assert_eq!(
            std::fs::read_to_string(project.path.join("foreign.txt")).unwrap(),
            "keep"
        );
        // Missing original checks and artifact still fail; retry never accepts old evidence.
        backend
            .handle_boss_operation(
                Some(employee),
                chain_result_op(chain.id, &retry, ResultDisposition::Success),
                &EventSink::detached(),
            )
            .unwrap();
        write_employee_final(&backend, employee, "retry evidence is incomplete");
        backend
            .finish_boss_employee(
                employee,
                false,
                waku_protocol::boss::EmployeeSettle::TurnFinished,
            )
            .unwrap();
        let chain = backend.boss.document().chains[0].clone();
        assert_eq!(chain.status, ChainStatus::Paused);
        assert_eq!(chain.current_step, 0);
        assert!(!chain.steps[0].attempts[1].handoff_accepted);
        remove_tree(root);
    }
}

/// A human's direct prompt to an expired chain-bound employee binds no
/// recorded retry source — resume means continue in the same checkout, so
/// dispatch verifies the shared workspace and resolves the live HEAD
/// rather than demanding a pin the direct-prompt path never records.
#[test]
fn chain_local_direct_prompt_resume_dispatches_at_live_head() {
    use waku_protocol::chains::ChainBaseSource;
    let root = std::env::temp_dir().join(format!("waku-chain-resume-{}", Uuid::new_v4()));
    let (backend, boss, head) = chain_backend(&root);
    let project = backend.task_state.lock().projects[0].clone();
    let outcome = backend
        .boss
        .create_outcome(Some(boss), "Direct resume", "Evidence verified")
        .unwrap();
    let mut definition = chain_test_definition(
        project.id,
        outcome.id,
        backend.boss.document().personas[0].id,
        1,
        head.clone(),
    );
    definition.steps[0].workspace = waku_protocol::AgentWorkspace::Local;
    definition.steps[0].base_revision = Some(ChainBaseSource::Bare("main".into()));
    backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Chain {
                action: ChainOperation::Create {
                    request_id: Uuid::new_v4(),
                    definition,
                },
            },
            &EventSink::detached(),
        )
        .unwrap();
    backend.run_summon_scheduler();
    let first = backend.boss.document().chains[0].steps[0].attempts[0]
        .employee_id
        .unwrap();
    backend
        .finish_boss_employee(
            first,
            false,
            waku_protocol::boss::EmployeeSettle::ProcessExited { mid_turn: true },
        )
        .unwrap();
    let chain = backend.boss.document().chains[0].clone();
    assert_eq!(chain.status, ChainStatus::Paused);
    // The human's direct prompt re-admits the employee — the fresh attempt
    // binds the session but records no source revision.
    backend
        .handle_boss_operation(
            None,
            BossOperation::Control {
                session_id: first,
                action: waku_protocol::boss::EmployeeControl::Prompt {
                    prompt: "continue".into(),
                    delivery: None,
                },
            },
            &EventSink::detached(),
        )
        .unwrap();
    let chain = backend.boss.document().chains[0].clone();
    assert_eq!(chain.steps[0].attempts.len(), 2);
    assert!(chain.steps[0].attempts[1].starting_revision.is_none());
    backend.run_summon_scheduler();
    let chain = backend.boss.document().chains[0].clone();
    assert_eq!(chain.steps[0].attempts[1].status, StepStatus::Working);
    assert_eq!(
        chain.steps[0].attempts[1].starting_revision.as_deref(),
        Some(head.as_str())
    );
    assert!(!backend.boss.employee(first).unwrap().expired());
    remove_tree(root);
}

#[test]
fn chain_terminal_failure_pauses_once_and_retry_continues() {
    let root = std::env::temp_dir().join(format!("waku-chain-fail-{}", Uuid::new_v4()));
    let (backend, boss, head) = chain_backend(&root);
    let project = backend.task_state.lock().projects[0].id;
    let personas = backend.boss.document().personas.clone();
    let outcome = backend
        .boss
        .create_outcome(Some(boss), "Investigate then verify", "Evidence verified")
        .unwrap();
    let BossResult::State { state } = backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Chain {
                action: ChainOperation::Create {
                    request_id: Uuid::new_v4(),
                    definition: chain_test_definition(
                        project,
                        outcome.id,
                        personas[0].id,
                        2,
                        head.clone(),
                    ),
                },
            },
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("chain state expected")
    };
    let chain_id = state.chains[0].id;
    let first = state.employees[0].clone();
    backend.run_summon_scheduler();
    // The employee dies mid-work — terminal failure seals and the chain
    // pauses with one exception for the incident.
    backend
        .finish_boss_employee(
            first.session_id,
            false,
            waku_protocol::boss::EmployeeSettle::ProcessExited { mid_turn: true },
        )
        .unwrap();
    let chain = backend.boss.document().chains[0].clone();
    assert_eq!(chain.status, ChainStatus::Paused);
    assert!(chain.attention.is_some());
    let attempt0 = &chain.steps[0].attempts[0];
    let sealed = attempt0.sealed.as_ref().unwrap();
    assert!(!sealed.accepted);
    assert_eq!(sealed.result.disposition, ResultDisposition::Failed);
    let reports = chain_reports(&backend, boss);
    assert_eq!(reports.len(), 1, "one exception per incident");
    assert!(reports[0].contains("paused"));
    backend.drive_chains();
    assert_eq!(
        chain_reports(&backend, boss).len(),
        1,
        "no stacked incident"
    );
    // Retry echoes the reconciled base — the daemon recorded it at seal.
    let document = backend.boss.document();
    let chain = &document.chains[0];
    let reconciled = chain.steps[0].attempts[0]
        .reconciled_retry_revision
        .clone()
        .expect("retry base recorded");
    backend
        .handle_boss_operation(
            Some(boss),
            chain_control_op(
                chain_id,
                chain.revision,
                ChainControl::Retry,
                Some(waku_protocol::chains::ChainBaseSource::Bare(reconciled)),
            ),
            &EventSink::detached(),
        )
        .unwrap();
    let document = backend.boss.document();
    let chain = &document.chains[0];
    assert_eq!(chain.steps[0].attempts.len(), 2);
    let retry = document
        .employees
        .iter()
        .find(|employee| employee.session_id != first.session_id)
        .unwrap()
        .clone();
    assert_eq!(
        Some(retry.session_id),
        chain.steps[0].attempts[1].employee_id
    );
    assert_eq!(
        chain.steps[0].attempts[1].starting_revision.as_deref(),
        Some(head.as_str())
    );
    // The retried attempt succeeds and the chain advances on its own.
    backend.run_summon_scheduler();
    let attempt1 = chain.steps[0].attempts[1].clone();
    backend
        .handle_boss_operation(
            Some(retry.session_id),
            chain_result_op(chain_id, &attempt1, ResultDisposition::Success),
            &EventSink::detached(),
        )
        .unwrap();
    write_employee_final(&backend, retry.session_id, "fixed this time");
    backend
        .finish_boss_employee(
            retry.session_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    let chain = backend.boss.document().chains[0].clone();
    assert_eq!(chain.current_step, 1);
    assert_eq!(chain.steps[0].status, StepStatus::Succeeded);
    remove_tree(root);
}

/// A chain defined once can name moving bases: a bare ref resolves when
/// the step admits, `previousStepLanded` cuts the successor's worktree at
/// the accepted landing, and a symbolic retry source resolves the same
/// way — the durable record only ever holds the commit id.
#[test]
fn chain_worktree_bases_resolve_at_step_admission() {
    use waku_protocol::chains::{ChainBaseKind, ChainBaseSource, ChainCodeEvidence};
    let root = std::env::temp_dir().join(format!("waku-chain-admit-base-{}", Uuid::new_v4()));
    let (backend, boss, head) = chain_backend(&root);
    let project = backend.task_state.lock().projects[0].clone();
    let personas = backend.boss.document().personas.clone();
    let outcome = backend
        .boss
        .create_outcome(Some(boss), "Land then extend", "both units landed")
        .unwrap();
    let git = |args: &[&str]| {
        let output = crate::command_env::search_path_command("git")
            .args(args)
            .current_dir(&project.path)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?} failed");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    };
    let mut definition =
        chain_test_definition(project.id, outcome.id, personas[0].id, 0, head.clone());
    definition.steps[0].base_revision = Some(ChainBaseSource::Bare("main".into()));
    definition.steps[1].workspace = waku_protocol::AgentWorkspace::Worktree;
    definition.steps[1].base_revision =
        Some(ChainBaseSource::Kinded(ChainBaseKind::PreviousStepLanded));
    definition.steps[1].max_retries = 1;
    let BossResult::State { state } = backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Chain {
                action: ChainOperation::Create {
                    request_id: Uuid::new_v4(),
                    definition,
                },
            },
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("chain state expected")
    };
    let chain_id = state.chains[0].id;
    let first = state.employees[0].clone();
    // The stored definition keeps the declared ref — the resolved commit
    // lands on the attempt record once the worktree exists.
    assert_eq!(
        state.chains[0].steps[0].definition.base_revision,
        Some(ChainBaseSource::Bare("main".into()))
    );
    backend.run_summon_scheduler();
    let attempt0 = backend.boss.document().chains[0].steps[0].attempts[0].clone();
    assert_eq!(attempt0.status, StepStatus::Working);
    assert_eq!(attempt0.starting_revision.as_deref(), Some(head.as_str()));
    let worktree0 = PathBuf::from(attempt0.workspace.clone().unwrap());
    // Step one "lands" a unit on main — step two must fork from it, not
    // from the create-time head.
    std::fs::write(project.path.join("unit.txt"), "step one's work").unwrap();
    git(&["add", "unit.txt"]);
    git(&["commit", "--quiet", "-m", "step one lands"]);
    let landed = git(&["rev-parse", "HEAD"]);
    let BossOperation::Chain { mut action } =
        chain_result_op(chain_id, &attempt0, ResultDisposition::Success)
    else {
        unreachable!()
    };
    if let ChainOperation::RecordResult { result, .. } = &mut action {
        result.code = Some(ChainCodeEvidence {
            workspace: worktree0.display().to_string(),
            source_revision: head.clone(),
            committed_revision: Some(landed.clone()),
            landed_revision: Some(landed.clone()),
            qa_branch: None,
            submission_id: None,
        });
    }
    backend
        .handle_boss_operation(
            Some(first.session_id),
            BossOperation::Chain { action },
            &EventSink::detached(),
        )
        .unwrap();
    write_employee_final(&backend, first.session_id, "unit landed");
    backend
        .finish_boss_employee(
            first.session_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    let document = backend.boss.document();
    let second = document
        .employees
        .iter()
        .find(|employee| employee.session_id != first.session_id)
        .unwrap()
        .clone();
    backend.run_summon_scheduler();
    let document = backend.boss.document();
    let attempt1 = &document.chains[0].steps[1].attempts[0];
    assert_eq!(attempt1.status, StepStatus::Working);
    assert_eq!(
        attempt1.starting_revision.as_deref(),
        Some(landed.as_str()),
        "step two's worktree forks at step one's landing"
    );
    let worktree1 = PathBuf::from(attempt1.workspace.clone().unwrap());
    assert!(
        worktree1.join("unit.txt").exists(),
        "the landed file is present in the successor's checkout"
    );
    // Step two's employee dies mid-work — a symbolic retry source
    // resolves to the same landing the reconciler recorded.
    backend
        .finish_boss_employee(
            second.session_id,
            false,
            waku_protocol::boss::EmployeeSettle::ProcessExited { mid_turn: true },
        )
        .unwrap();
    let chain = backend.boss.document().chains[0].clone();
    assert_eq!(chain.status, ChainStatus::Paused);
    assert_eq!(
        chain.steps[1].attempts[0]
            .reconciled_retry_revision
            .as_deref(),
        Some(landed.as_str())
    );
    backend
        .handle_boss_operation(
            Some(boss),
            chain_control_op(
                chain_id,
                chain.revision,
                ChainControl::Retry,
                Some(ChainBaseSource::Kinded(ChainBaseKind::PreviousStepLanded)),
            ),
            &EventSink::detached(),
        )
        .unwrap();
    let chain = backend.boss.document().chains[0].clone();
    assert_eq!(chain.steps[1].attempts.len(), 2);
    assert_eq!(
        chain.steps[1].attempts[1].starting_revision.as_deref(),
        Some(landed.as_str())
    );
    backend.run_summon_scheduler();
    let document = backend.boss.document();
    let retried = &document.chains[0].steps[1].attempts[1];
    assert_eq!(retried.status, StepStatus::Working);
    let workspace = document
        .employees
        .iter()
        .find(|employee| Some(employee.session_id) == retried.employee_id)
        .and_then(|employee| {
            backend
                .task_state
                .lock()
                .sessions
                .iter()
                .find(|session| session.id == employee.session_id)
                .and_then(|session| session.workspace.path().map(Path::to_path_buf))
        })
        .unwrap();
    assert!(workspace.join("unit.txt").exists());
    remove_tree(root);
}

/// The supervisor id recorded at Create goes stale when the boss session
/// rotates — admission must fall back to the live session rather than
/// strand the retry summoning under a dead caller.
#[test]
fn chain_retry_admission_survives_boss_rotation() {
    let root = std::env::temp_dir().join(format!("waku-chain-rotate-{}", Uuid::new_v4()));
    let (backend, boss, head) = chain_backend(&root);
    let project = backend.task_state.lock().projects[0].id;
    let personas = backend.boss.document().personas.clone();
    let outcome = backend
        .boss
        .create_outcome(Some(boss), "Investigate then verify", "Evidence verified")
        .unwrap();
    let BossResult::State { state } = backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Chain {
                action: ChainOperation::Create {
                    request_id: Uuid::new_v4(),
                    definition: chain_test_definition(
                        project,
                        outcome.id,
                        personas[0].id,
                        2,
                        head.clone(),
                    ),
                },
            },
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("chain state expected")
    };
    let chain_id = state.chains[0].id;
    let first = state.employees[0].clone();
    backend.run_summon_scheduler();
    backend
        .finish_boss_employee(
            first.session_id,
            false,
            waku_protocol::boss::EmployeeSettle::ProcessExited { mid_turn: true },
        )
        .unwrap();
    let chain = backend.boss.document().chains[0].clone();
    assert_eq!(chain.status, ChainStatus::Paused);
    assert_eq!(chain.supervisor_id, Some(boss));
    let reconciled = chain.steps[0].attempts[0]
        .reconciled_retry_revision
        .clone()
        .expect("retry base recorded");
    // Rotation swaps the boss session — the stored supervisor id is dead
    // now, but the retry still admits under the live one.
    let rotated = Uuid::new_v4();
    backend.boss.replace_session_id(boss, rotated).unwrap();
    backend
        .handle_boss_operation(
            Some(rotated),
            chain_control_op(
                chain_id,
                chain.revision,
                ChainControl::Retry,
                Some(waku_protocol::chains::ChainBaseSource::Bare(reconciled)),
            ),
            &EventSink::detached(),
        )
        .unwrap();
    let document = backend.boss.document();
    let chain = &document.chains[0];
    assert_eq!(chain.steps[0].attempts.len(), 2);
    let retry = document
        .employees
        .iter()
        .find(|employee| employee.session_id != first.session_id)
        .unwrap()
        .clone();
    assert_eq!(
        Some(retry.session_id),
        chain.steps[0].attempts[1].employee_id
    );
    assert_eq!(retry.supervisor_id, rotated);
    remove_tree(root);
}

/// A chain exception whose report already reached the retired Boss chat
/// must not re-deliver to the successor — the landed check spans the
/// rotation lineage, so a refresh cannot turn one incident into a second
/// wake on the fresh chat.
#[test]
fn chain_exception_report_dedupes_across_boss_rotation() {
    use waku_boss::rotation_continuity::ContinuityLedger;
    let root = std::env::temp_dir().join(format!("waku-chain-rotate-report-{}", Uuid::new_v4()));
    let (backend, boss, head) = chain_backend(&root);
    // Open repairs the seeded row into a real Boss chat so the session
    // lineage exists for the journal to name.
    assert_eq!(rotation_boss(&backend), boss);
    let project = backend.task_state.lock().projects[0].id;
    let personas = backend.boss.document().personas.clone();
    let outcome = backend
        .boss
        .create_outcome(Some(boss), "Investigate then verify", "Evidence verified")
        .unwrap();
    let BossResult::State { state } = backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Chain {
                action: ChainOperation::Create {
                    request_id: Uuid::new_v4(),
                    definition: chain_test_definition(
                        project,
                        outcome.id,
                        personas[0].id,
                        2,
                        head.clone(),
                    ),
                },
            },
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("chain state expected")
    };
    let first = state.employees[0].clone();
    backend.run_summon_scheduler();
    // The employee dies mid-work — terminal failure seals and the chain
    // pauses with one exception reported to the live boss chat.
    backend
        .finish_boss_employee(
            first.session_id,
            false,
            waku_protocol::boss::EmployeeSettle::ProcessExited { mid_turn: true },
        )
        .unwrap();
    let chain = backend.boss.document().chains[0].clone();
    assert_eq!(chain.status, ChainStatus::Paused);
    assert!(chain.attention.is_some());
    assert_eq!(
        chain_reports(&backend, boss).len(),
        1,
        "one exception per incident"
    );
    let original_report = backend
        .task_state
        .lock()
        .sessions
        .iter()
        .find(|s| s.id == boss)
        .unwrap()
        .messages
        .iter()
        .find(|m| m.content.contains("Employee chain"))
        .unwrap()
        .id;
    // Settle the delivered report, then refresh under an incident. Its
    // transcript identity must prevent another delivery on the successor.
    record_boss_event(
        &backend.task_state,
        &backend.task_store,
        boss,
        &DriverEvent::TurnFinished {
            success: true,
            summary: None,
            summary_i18n: None,
        },
    )
    .unwrap();
    let now = crate::model::unix_time();
    ContinuityLedger::update(&root.join("boss/continuity.json"), |ledger| {
        ledger.record_compaction_incident(boss, now, "provider compaction");
    })
    .unwrap();
    install_legacy_boss_rotation(&backend, now + 1).unwrap();
    let successor = backend.boss.identity_and_session().1.unwrap();
    assert_ne!(successor, boss);
    // The predecessor already received the report. Lineage dedupe prevents
    // repeated drive passes from waking the successor for the same incident.
    backend.drive_chains();
    backend.drive_chains();
    assert!(chain_reports(&backend, successor).is_empty());
    assert_eq!(chain_reports(&backend, boss).len(), 1);
    assert!(
        backend
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|s| s.id == boss)
            .unwrap()
            .messages
            .iter()
            .any(|m| m.id == original_report)
    );
    drop(backend);
    remove_tree(root);
}

#[test]
fn chain_restart_recovers_at_admission_and_handoff_boundaries() {
    let root = std::env::temp_dir().join(format!("waku-chain-restart-{}", Uuid::new_v4()));
    let (backend, boss, head) = chain_backend(&root);
    let project = backend.task_state.lock().projects[0].id;
    let personas = backend.boss.document().personas.clone();
    let outcome = backend
        .boss
        .create_outcome(Some(boss), "Investigate then verify", "Evidence verified")
        .unwrap();
    let mut definition =
        chain_test_definition(project, outcome.id, personas[0].id, 0, head.clone());
    definition.steps[0].service_tier = Some("fast".into());
    let BossResult::State { state } = backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Chain {
                action: ChainOperation::Create {
                    request_id: Uuid::new_v4(),
                    definition,
                },
            },
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("chain state expected")
    };
    let chain_id = state.chains[0].id;
    let first = state.employees[0].clone();
    drop(backend);
    // Restart after admission but before dispatch — the durable ticket and
    // binding survive; driving replays the same identity, never a second
    // admission.
    let mut backend = reopen_backend(&root);
    backend.remove_session_shell(first.session_id);
    backend.runtime_test_start = Some(Arc::new(|_, options, _| {
        assert_eq!(options.service_tier.as_deref(), Some("fast"));
        Ok(DriverHandle::from_control(Arc::new(
            CaptureDriver::default(),
        )))
    }));
    backend.drive_chains();
    let document = backend.boss.document();
    // The admission-boundary attempt never executed — no pause, no
    // exception, the binding replays through the queue.
    assert_eq!(document.chains[0].status, ChainStatus::Queued);
    assert!(document.chains[0].attention.is_none());
    assert_eq!(document.employees.len(), 1);
    assert_eq!(
        Some(first.session_id),
        document.chains[0].steps[0].attempts[0].employee_id
    );
    // Dispatch after the restart rebuilds the memory-only shell and lands
    // the same Starting/Working observations — deduped, never doubled.
    backend.run_summon_scheduler();
    assert_eq!(
        backend.boss.document().chains[0].steps[0].attempts[0].status,
        StepStatus::Working
    );
    assert_eq!(backend.boss.document().employees.len(), 1);
    // Restart between seal and successor admission — the waiting attempt
    // the advance wrote is what the next drive admits.
    let attempt0 = document.chains[0].steps[0].attempts[0].clone();
    backend
        .handle_boss_operation(
            Some(first.session_id),
            chain_result_op(chain_id, &attempt0, ResultDisposition::Success),
            &EventSink::detached(),
        )
        .unwrap();
    write_employee_final(&backend, first.session_id, "sealed before the crash");
    backend
        .finish_boss_employee(
            first.session_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    drop(backend);
    let backend = reopen_backend(&root);
    backend.drive_chains();
    let document = backend.boss.document();
    let chain = &document.chains[0];
    assert_eq!(chain.current_step, 1);
    assert_eq!(document.employees.len(), 2);
    let successor = document
        .employees
        .iter()
        .find(|employee| employee.session_id != first.session_id)
        .unwrap();
    assert_eq!(
        Some(successor.session_id),
        chain.steps[1].attempts[0].employee_id
    );
    // The successor dispatch replays across the restart the same way.
    backend.run_summon_scheduler();
    assert_eq!(
        backend.boss.document().chains[0].steps[1].attempts[0].status,
        StepStatus::Working
    );
    assert_eq!(backend.boss.document().employees.len(), 2);
    remove_tree(root);
}

/// Archiving a queued chain step's task is the owner's stop — durable on
/// the roster record, so a restart seals the attempt instead of
/// reconstructing the shell and dispatching work that was put away.
#[test]
fn chain_archived_queued_attempt_stays_stopped_after_restart() {
    let root = std::env::temp_dir().join(format!("waku-chain-archived-{}", Uuid::new_v4()));
    let (backend, boss, head) = chain_backend(&root);
    let project = backend.task_state.lock().projects[0].id;
    let personas = backend.boss.document().personas.clone();
    let outcome = backend
        .boss
        .create_outcome(Some(boss), "Investigate then verify", "Evidence verified")
        .unwrap();
    let BossResult::State { state } = backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Chain {
                action: ChainOperation::Create {
                    request_id: Uuid::new_v4(),
                    definition: chain_test_definition(
                        project,
                        outcome.id,
                        personas[0].id,
                        0,
                        head.clone(),
                    ),
                },
            },
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("chain state expected")
    };
    let first = state.employees[0].clone();
    // The archive stops the ticket through the roster — a restart carries
    // the sealed pause, never a reconstructed shell.
    backend.archive_sessions(&[first.session_id]).unwrap();
    let chain = backend.boss.document().chains[0].clone();
    assert_eq!(chain.status, ChainStatus::Paused);
    assert_eq!(chain.steps[0].attempts[0].status, StepStatus::Failed);
    drop(backend);
    let backend = reopen_backend(&root);
    backend.drive_chains();
    backend.run_summon_scheduler();
    let document = backend.boss.document();
    let chain = &document.chains[0];
    assert_eq!(chain.status, ChainStatus::Paused);
    let attempt = &chain.steps[0].attempts[0];
    assert_eq!(attempt.status, StepStatus::Failed);
    assert!(
        attempt
            .sealed
            .as_ref()
            .is_some_and(|sealed| !sealed.accepted)
    );
    let employee = document
        .employees
        .iter()
        .find(|employee| employee.session_id == first.session_id)
        .unwrap();
    assert!(employee.expired());
    assert_eq!(
        document.employees.len(),
        1,
        "no successor admission and no resurrected ticket"
    );
    assert!(
        backend
            .task_state
            .lock()
            .sessions
            .iter()
            .all(|session| session.id != first.session_id || session.archived_at.is_some())
    );
    remove_tree(root);
}

#[test]
fn chain_controls_win_the_finish_race() {
    let root = std::env::temp_dir().join(format!("waku-chain-controls-{}", Uuid::new_v4()));
    let (backend, boss, head) = chain_backend(&root);
    let project = backend.task_state.lock().projects[0].id;
    let personas = backend.boss.document().personas.clone();
    let create = |backend: &WakuBackend| {
        // Each chain needs its own outcome — a finisher reservation is unique.
        let outcome = backend
            .boss
            .create_outcome(Some(boss), "Investigate then verify", "Evidence verified")
            .unwrap();
        let BossResult::State { state } = backend
            .handle_boss_operation(
                Some(boss),
                BossOperation::Chain {
                    action: ChainOperation::Create {
                        request_id: Uuid::new_v4(),
                        definition: chain_test_definition(
                            project,
                            outcome.id,
                            personas[0].id,
                            0,
                            head.clone(),
                        ),
                    },
                },
                &EventSink::detached(),
            )
            .unwrap()
        else {
            panic!("chain state expected")
        };
        state.chains.last().unwrap().id
    };
    // Pause racing a successful finish: the control lands while the
    // attempt still runs, the terminal seals retained, and the hold wins
    // — a reducer-level control avoids the synchronous drive that a full
    // operation would run first.
    let chain_id = create(&backend);
    let first = backend.boss.document().employees[0].clone();
    backend.run_summon_scheduler();
    let attempt0 = backend.boss.document().chains[0].steps[0].attempts[0].clone();
    backend
        .handle_boss_operation(
            Some(first.session_id),
            chain_result_op(chain_id, &attempt0, ResultDisposition::Success),
            &EventSink::detached(),
        )
        .unwrap();
    let revision = backend.boss.document().chains[0].revision;
    backend
        .boss
        .chain_operation(
            Some(boss),
            ChainOperation::Control {
                chain_id,
                expected_revision: revision,
                control: ChainControl::Pause,
                source_revision: None,
            },
        )
        .unwrap();
    assert_eq!(
        backend.boss.document().chains[0].status,
        ChainStatus::Pausing
    );
    write_employee_final(&backend, first.session_id, "done — but paused");
    backend
        .finish_boss_employee(
            first.session_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    let chain = backend.boss.document().chains[0].clone();
    assert_eq!(chain.status, ChainStatus::Paused, "the hold wins the race");
    assert_eq!(chain.current_step, 0);
    let sealed = chain.steps[0].attempts[0].sealed.as_ref().unwrap();
    assert!(sealed.accepted, "produced evidence stays retained");
    // The owner paused — an owner-initiated hold owes nobody an exception.
    assert!(chain_reports(&backend, boss).is_empty());
    // Resume completes the deferred advance — a fresh successor admits.
    backend
        .handle_boss_operation(
            Some(boss),
            chain_control_op(chain_id, chain.revision, ChainControl::Resume, None),
            &EventSink::detached(),
        )
        .unwrap();
    let chain = backend.boss.document().chains[0].clone();
    assert_eq!(chain.current_step, 1);
    assert!(chain.steps[1].attempts[0].employee_id.is_some());
    // Cancel racing a finish cancels the chain outright — work retained,
    // no exception, no report.
    let chain_id = create(&backend);
    let second = backend
        .boss
        .document()
        .employees
        .iter()
        .find(|employee| {
            !backend.boss.document().chains[0]
                .steps
                .iter()
                .flat_map(|step| step.attempts.iter())
                .any(|attempt| attempt.employee_id == Some(employee.session_id))
        })
        .cloned()
        .unwrap();
    let revision = backend
        .boss
        .document()
        .chains
        .iter()
        .find(|chain| chain.id == chain_id)
        .unwrap()
        .revision;
    backend
        .boss
        .chain_operation(
            Some(boss),
            ChainOperation::Control {
                chain_id,
                expected_revision: revision,
                control: ChainControl::Cancel,
                source_revision: None,
            },
        )
        .unwrap();
    write_employee_final(&backend, second.session_id, "finished during cancel");
    backend
        .finish_boss_employee(
            second.session_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    let document = backend.boss.document();
    let chain = document
        .chains
        .iter()
        .find(|chain| chain.id == chain_id)
        .unwrap();
    assert_eq!(chain.status, ChainStatus::Cancelled);
    let attempt = &chain.steps[0].attempts[0];
    assert!(attempt.sealed.is_some(), "cancelled work retains its seal");
    // Owner-initiated controls surface nothing — no exception, no report.
    let landed = chain_reports(&backend, boss);
    assert!(landed.is_empty(), "unexpected reports: {landed:?}");
    remove_tree(root);
}

#[test]
fn chain_employees_keep_reports_quiet_and_allow_direct_resume() {
    let root = std::env::temp_dir().join(format!("waku-chain-quiet-{}", Uuid::new_v4()));
    let (backend, boss, head) = chain_backend(&root);
    let project = backend.task_state.lock().projects[0].id;
    let personas = backend.boss.document().personas.clone();
    let outcome = backend
        .boss
        .create_outcome(Some(boss), "Investigate then verify", "Evidence verified")
        .unwrap();
    let BossResult::State { state } = backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Chain {
                action: ChainOperation::Create {
                    request_id: Uuid::new_v4(),
                    definition: chain_test_definition(
                        project,
                        outcome.id,
                        personas[0].id,
                        0,
                        head.clone(),
                    ),
                },
            },
            &EventSink::detached(),
        )
        .unwrap()
    else {
        panic!("chain state expected")
    };
    let employee = state.employees[0].clone();
    backend.run_summon_scheduler();
    // A chain-bound blocker stays quiet — the sealed disposition carries it.
    backend
        .handle_boss_operation(
            Some(employee.session_id),
            BossOperation::ReportBlocker {
                message: "stuck on credentials".into(),
            },
            &EventSink::detached(),
        )
        .unwrap();
    let mut task_state = backend.task_state.lock();
    let session = task_state
        .sessions
        .iter_mut()
        .find(|session| session.id == boss)
        .unwrap();
    backend.task_store.hydrate(session).unwrap();
    assert!(
        !session
            .queued_messages
            .iter()
            .any(|queued| queued.content.contains("blocker")),
        "no report-blocker wake for chain employees"
    );
    drop(task_state);
    // A direct human prompt can revive the latest released chain employee.
    backend
        .finish_boss_employee(
            employee.session_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    let prior = backend.boss.document().chains[0].steps[0].attempts[0].clone();
    let submission_id = Uuid::new_v4();
    let send = |backend: &WakuBackend| {
        backend.employee_composer_prompt(
            employee.session_id,
            submission_id,
            "continue with the supplied credentials".into(),
            AgentPromptDelivery::Queue,
            &EventSink::detached(),
        )
    };
    let control = backend.boss.document().employee_prompt_controls[&employee.session_id].clone();
    assert!(control.reason.is_none());
    assert!(control.resumes);
    let error = backend
        .handle_boss_operation(
            Some(boss),
            BossOperation::Control {
                session_id: employee.session_id,
                action: waku_protocol::boss::EmployeeControl::Prompt {
                    prompt: "autonomous retry".into(),
                    delivery: None,
                },
            },
            &EventSink::detached(),
        )
        .unwrap_err();
    assert!(error.to_string().contains("chain controls"));
    send(&backend).unwrap();
    send(&backend).unwrap(); // The same accepted submission cannot create another attempt.
    let document = backend.boss.document();
    let chain = &document.chains[0];
    assert_eq!(chain.status, ChainStatus::Working);
    assert_eq!(chain.steps[0].attempts.len(), 2);
    assert_eq!(
        serde_json::to_value(&chain.steps[0].attempts[0]).unwrap(),
        serde_json::to_value(&prior).unwrap()
    );
    let next = chain.steps[0].attempts[1].clone();
    assert_eq!(next.employee_id, Some(employee.session_id));
    assert_ne!(next.id, prior.id);
    assert_ne!(next.dispatch_id, prior.dispatch_id);
    assert!(next.provisional_result.is_none());
    assert!(next.sealed.is_none());
    backend.run_summon_scheduler();
    let document = backend.boss.document();
    assert_eq!(document.chains[0].steps[0].attempts.len(), 2);
    assert_eq!(
        document.chains[0].steps[0].attempts[1].status,
        StepStatus::Working
    );
    // The resumed execution records fresh evidence and advances normally.
    backend
        .handle_boss_operation(
            Some(employee.session_id),
            chain_result_op(document.chains[0].id, &next, ResultDisposition::Success),
            &EventSink::detached(),
        )
        .unwrap();
    write_employee_final(&backend, employee.session_id, "credentials worked");
    backend
        .finish_boss_employee(
            employee.session_id,
            false,
            waku_protocol::boss::EmployeeSettle::TurnFinished,
        )
        .unwrap();
    assert_eq!(backend.boss.document().chains[0].current_step, 1);
    drop(backend);
    let backend = reopen_backend(&root);
    send(&backend).unwrap(); // Accepted receipts survive restart, even after a successor owns the chain.
    let document = backend.boss.document();
    assert_eq!(document.chains[0].current_step, 1);
    assert_eq!(document.chains[0].steps[0].attempts.len(), 2);
    remove_tree(root);
}

#[test]
fn automation_runs_wait_for_their_own_delivered_turns() {
    use waku_protocol::automations::{
        AutomationRun, AutomationRunStatus, AutomationTrigger, AutomationsState,
    };
    let root = std::env::temp_dir().join(format!("automation-turns-{}", Uuid::new_v4()));
    let store = StateStore::daemon(root.join("app.db"));
    let mut state = PersistedState::fresh(root.join("repo"));
    let session_id = state.sessions[0].id;
    let unrelated_turn = state.sessions[0].begin_turn("unrelated human prompt");
    store.save(&mut state).unwrap();
    let messages = [Uuid::new_v4(), Uuid::new_v4()];
    let run_ids = [Uuid::new_v4(), Uuid::new_v4()];
    let mut document = AutomationsState::default();
    for index in 0..2 {
        document.runs.push(AutomationRun {
            id: run_ids[index],
            automation_id: Uuid::new_v4(),
            trigger: AutomationTrigger::Manual,
            status: AutomationRunStatus::Pending,
            scheduled_for: 123,
            started_at: None,
            finished_at: None,
            session_id: Some(session_id),
            message_id: Some(messages[index]),
            turn_id: None,
            error: None,
            precheck: None,
            refusal_key: None,
            refusal_count: 0,
            created_at: 123,
            updated_at: 123,
        });
    }
    let backend = WakuBackend::new(
        DaemonSettingsStore::open(root.join("settings.json")).unwrap(),
        store,
    )
    .unwrap();
    // These are newly accepted live runs, not interrupted records loaded
    // at boot. Restart reconciliation is covered by the durability tests.
    backend.automations.accept_test_runs(document.runs).unwrap();
    let capture = Arc::new(CaptureDriver::default());
    let driver = DriverHandle::from_control(capture.clone());
    let runtime_id = Uuid::new_v4();
    backend.sessions.lock().insert(
        session_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id,
            driver: driver.clone(),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: true,
            computer_use_available: false,
            provider: ProviderKind::Claude,
            cwd: root.join("repo"),
        },
    );
    let sink = EventSink::detached().begin_session_runtime(session_id, runtime_id);
    for (index, message_id) in messages.iter().enumerate() {
        backend
            .queue_agent_prompt_with_id(
                session_id,
                format!("automation {index}"),
                None,
                false,
                Some(*message_id),
                None,
                &sink,
            )
            .unwrap();
    }
    assert!(capture.prompts.lock().is_empty());
    assert!(
        backend
            .automations
            .document()
            .runs
            .iter()
            .all(|run| run.status == AutomationRunStatus::Pending)
    );
    // Recheck under the persistence lock if a human prompt raced a drain.
    assert!(matches!(
        persist_agent_prompt(
            &backend.task_state,
            &backend.task_store,
            session_id,
            "automation 0",
            Uuid::new_v4(),
            messages[0],
            None,
            Some(messages[0]),
            false,
            None,
            None,
            false,
            true,
            &[session_id]
        )
        .unwrap(),
        PromptPersistence::Waiting
    ));
    // A persisted prompt holds the queue before the provider's first event.
    backend
        .drain_agent_queue(session_id, &driver, &sink)
        .unwrap();
    assert!(capture.prompts.lock().is_empty());
    backend
        .agent
        .note_driver_event(session_id, &DriverEvent::TurnStarted);
    // Parking does not let the automation join or supersede the unrelated turn.
    backend
        .agent
        .note_driver_event(session_id, &DriverEvent::TurnParked);
    backend
        .drain_agent_queue(session_id, &driver, &sink)
        .unwrap();
    assert!(capture.prompts.lock().is_empty());
    assert!(capture.steers.lock().is_empty());

    // Drive the real forwarder synchronously, one finished turn at a time.
    let settle = || {
        let (wake, _wakes) = smol::channel::bounded(1);
        let (sender, receiver) = driver::event_channel(wake);
        sender
            .send(DriverEvent::TurnFinished {
                success: true,
                summary: None,
                summary_i18n: None,
            })
            .unwrap();
        drop(sender);
        forward_driver_events(
            session_id,
            runtime_id,
            receiver,
            sink.clone(),
            driver.clone(),
            backend.agent.clone(),
            backend.task_state.clone(),
            backend.task_store.clone(),
            backend.sessions.clone(),
            backend.runtime_lifecycles.clone(),
            backend.automations.clone(),
            backend.boss.clone(),
            backend.auto_prompts.clone(),
            backend.repo_maps.clone(),
            backend.data_dir.clone(),
        );
    };
    settle();
    let runs = backend.automations.document().runs;
    assert_eq!(runs[0].status, AutomationRunStatus::Running);
    assert_eq!(runs[1].status, AutomationRunStatus::Pending);
    assert_ne!(runs[0].turn_id, Some(unrelated_turn));
    assert_eq!(capture.prompts.lock().len(), 1);
    backend.automations.note_driver_event(
        session_id,
        Some(unrelated_turn),
        &DriverEvent::TurnFinished {
            success: true,
            summary: None,
            summary_i18n: None,
        },
    );
    assert_eq!(
        backend.automations.document().runs[0].status,
        AutomationRunStatus::Running
    );
    // The queue reserves the first turn before any provider TurnStarted.
    backend
        .drain_agent_queue(session_id, &driver, &sink)
        .unwrap();
    assert_eq!(capture.prompts.lock().len(), 1);
    settle();
    let runs = backend.automations.document().runs;
    assert_eq!(runs[0].status, AutomationRunStatus::Completed);
    assert_eq!(runs[1].status, AutomationRunStatus::Running);
    assert_ne!(runs[0].turn_id, runs[1].turn_id);
    assert_eq!(capture.prompts.lock().len(), 2);
    settle();
    let reopened = AutomationService::open(root.join("automations.json"))
        .unwrap()
        .document();
    assert!(
        reopened
            .runs
            .iter()
            .all(|run| run.status == AutomationRunStatus::Completed)
    );
    let detail = backend
        .task_store
        .load_session_detail(session_id)
        .unwrap()
        .unwrap();
    assert!(detail.queued_messages.is_empty());
    for run in reopened.runs {
        assert!(detail.messages.iter().any(|message| Some(message.id) == run.message_id && message.turn_id == run.turn_id));
    }
    backend.shutdown();
    drop(backend);
    remove_tree(root);
}

/// Contract checks stop before any resource claim or provider launch.
#[test]
fn plan_binding_revalidates_inherited_authority_before_dispatch() {
    use waku_protocol::boss::{
        AdmissionBlocker, BossResult, ModelLimit, PlanAssignmentKind, PlanFailureKind,
    };
    let root = std::env::temp_dir().join(format!("plan-binding-dispatch-{}", Uuid::new_v4()));
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let (backend, boss) = summon_test_backend(&root);
    backend.boss.set_session_id(boss).unwrap();
    backend
        .boss
        .set_resource_policy(
            None,
            backend.boss.document().resource_policy.revision,
            vec![ModelLimit {
                provider: ProviderKind::Codex,
                model: "gpt-5.5".into(),
                live_limit: 0,
                hard_cap: 0,
            }],
            None,
        )
        .unwrap();
    let plan = boss_plan("plans/bound.md", &["Implement"]);
    backend.boss.add_plan(plan.clone()).unwrap();
    let reviewed = review_plan_fixture(&backend, &plan.plan_file);
    backend
        .boss
        .finalize_plan(&plan.plan_file, None, 1, &reviewed)
        .unwrap();
    let outcome = backend
        .boss
        .create_outcome(None, "Inherited", "Pass the check")
        .unwrap();
    backend
        .boss
        .attach_plan(None, outcome.id, &plan.plan_file)
        .unwrap();
    let mut operation = summon_op(
        &backend,
        &root,
        "Bound implementation",
        ProviderKind::Codex,
        Some("gpt-5.5"),
    );
    if let waku_protocol::boss::BossOperation::Summon {
        outcome_id,
        item,
        assignment_kind,
        ..
    } = &mut operation
    {
        *outcome_id = Some(outcome.id);
        *item = Some(plan.items[0].id);
        *assignment_kind = Some(PlanAssignmentKind::Implementation);
    }
    let BossResult::Summoned { session_id, .. } = backend
        .handle_boss_operation(Some(boss), operation, &EventSink::detached())
        .unwrap()
    else {
        panic!("expected accepted queued assignment");
    };
    let employee = backend.boss.employee(session_id).unwrap();
    assert_eq!(employee.plan_id, Some(plan.id));
    assert!(
        employee
            .plan_binding
            .as_ref()
            .unwrap()
            .revision_id
            .is_some()
    );
    assert!(backend.sessions.lock().get(&session_id).is_none());
    let other = boss_plan("plans/other-bound.md", &[]);
    backend.boss.add_plan(other.clone()).unwrap();
    let reviewed = review_plan_fixture(&backend, &other.plan_file);
    backend
        .boss
        .finalize_plan(&other.plan_file, None, 2, &reviewed)
        .unwrap();
    backend
        .boss
        .attach_plan(None, outcome.id, &other.plan_file)
        .unwrap();
    assert!(!backend.dispatch_queued_head(&employee).unwrap());
    let unchanged = backend.boss.employee(session_id).unwrap();
    assert_eq!(unchanged.plan_binding, employee.plan_binding);
    assert!(
        unchanged
            .ticket
            .unwrap()
            .blocked_by
            .iter()
            .any(|reason| matches!(reason,
        AdmissionBlocker::Plan { error } if error.kind == PlanFailureKind::BindingChanged))
    );
    assert!(backend.sessions.lock().get(&session_id).is_none());
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn plan_approval_rejects_missing_review_and_changed_review_before_freezing() {
    use waku_protocol::boss::{BossOperation, BossResult, PlanFailureKind};
    let root = std::env::temp_dir().join(format!("plan-approval-preview-{}", Uuid::new_v4()));
    let (backend, boss) = surface_test_backend(&root);
    backend.boss.set_session_id(boss).unwrap();
    let mut plan = boss_plan("plans/preview.md", &[]);
    // A legacy freeze is eligible for explicit human reconfirmation even
    // after the planning session has archived; original history stays intact.
    plan.finalized_at = Some(1);
    backend.boss.add_plan(plan.clone()).unwrap();
    let reviewed = review_plan_fixture(&backend, &plan.plan_file);
    let result = backend
        .handle_boss_operation(
            None,
            BossOperation::FinalizePlan {
                plan_file: Some(plan.plan_file.clone()),
                items: None,
                reviewed: None,
            },
            &EventSink::detached(),
        )
        .unwrap();
    assert!(
        matches!(result, BossResult::PlanRejected { error } if error.kind == PlanFailureKind::ContentChanged)
    );
    std::fs::write(
        backend.boss.plan_document_path(&plan.plan_file).unwrap(),
        "changed after preview",
    )
    .unwrap();
    let result = backend
        .handle_boss_operation(
            None,
            BossOperation::FinalizePlan {
                plan_file: Some(plan.plan_file.clone()),
                items: None,
                reviewed: Some(reviewed),
            },
            &EventSink::detached(),
        )
        .unwrap();
    assert!(
        matches!(result, BossResult::PlanRejected { error } if error.kind == PlanFailureKind::ContentChanged)
    );
    assert!(
        backend
            .boss
            .plan_for_file(&plan.plan_file)
            .unwrap()
            .approved_revisions
            .is_empty()
    );
    let reviewed = backend.boss.preview_plan(&plan.plan_file).unwrap().0;
    let result = backend
        .handle_boss_operation(
            None,
            BossOperation::FinalizePlan {
                plan_file: Some(plan.plan_file.clone()),
                items: None,
                reviewed: Some(reviewed),
            },
            &EventSink::detached(),
        )
        .unwrap();
    assert!(matches!(result, BossResult::PlanFinalized { .. }));
    let captured = backend.boss.plan_for_file(&plan.plan_file).unwrap();
    assert_eq!(captured.finalized_at, Some(1));
    assert_eq!(captured.approved_revisions.len(), 1);
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

/// Exercise the real preflight, durable recovery and provider event pump while
/// substituting only the external provider process.
#[test]
fn plan_delivery_runtime_delivers_before_execution_and_recovers_exact_revision() {
    use waku_protocol::boss::{BossOperation, EmployeeControl};
    let root = std::env::temp_dir().join(format!("plan-delivery-runtime-{}", Uuid::new_v4()));
    let (mut backend, session_id) = runtime_generation_launch_fixture(&root, true);
    runtime_generation_configure_launch(&mut backend, &root);
    let plan = boss_plan("plans/runtime-bound.md", &[]);
    backend.boss.add_plan(plan.clone()).unwrap();
    let reviewed = review_plan_fixture(&backend, &plan.plan_file);
    backend
        .boss
        .finalize_plan(&plan.plan_file, None, 1, &reviewed)
        .unwrap();
    backend
        .boss
        .set_employee_plan(session_id, Some(Some(plan.plan_file.clone())), None)
        .unwrap();
    let capture = Arc::new(CaptureDriver::default());
    let raw = capture.clone();
    let transport = Arc::new(Mutex::new(None::<driver::DriverEventSender>));
    let sender = transport.clone();
    backend.runtime_test_start = Some(Arc::new(move |_, _, events| {
        *sender.lock() = Some(events);
        Ok(DriverHandle::from_control(raw.clone()))
    }));
    let source = EventSink::detached();
    let (generation, driver) = backend.ensure_agent_runtime(session_id, &source).unwrap();
    driver.prompt("IMPLEMENT_SENTINEL".into());
    // One verified delivery boundary: the complete approved bytes and the
    // brief reach provider input together — no review turn, no ack line.
    let first = capture.prompts.lock()[0].clone();
    assert!(first.contains("# Reviewed fixture\n"));
    assert!(first.contains("IMPLEMENT_SENTINEL"));
    assert!(!first.contains("PLAN-ACK "));
    // A mutable path can change without changing what this attempt receives.
    std::fs::write(
        backend.boss.plan_document_path(&plan.plan_file).unwrap(),
        "mutable lookalike",
    )
    .unwrap();
    let gate = backend.sessions.lock()[&session_id]
        .plan_gate
        .clone()
        .unwrap();
    // Submission alone is not verified delivery.
    assert!(!gate.delivered());
    // Rewrite the durable receipt as a legacy acknowledgement-era record: a
    // reviewing-phase attempt still recovers its withheld brief through the
    // delivery contract — no fresh approval is required while the original
    // approved binding is valid.
    let storage_root = dunce::canonicalize(backend.task_store.path().parent().unwrap()).unwrap();
    let attempt_dir = storage_root
        .join("plan-delivery")
        .join(session_id.to_string());
    let attempt: Uuid = std::fs::read_to_string(attempt_dir.join("current-attempt"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let record = attempt_dir.join(attempt.to_string()).join("delivery.json");
    let mut stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
    stored["receipt"]["phase"] = "reviewing".into();
    std::fs::write(&record, serde_json::to_vec(&stored).unwrap()).unwrap();
    drop_detached(backend.remove_runtime(session_id, Some(generation), false));
    let (fresh_generation, fresh) = backend.ensure_agent_runtime(session_id, &source).unwrap();
    assert_ne!(generation, fresh_generation);
    // Recovered withheld briefs deliver immediately — no waiting prompt —
    // and still carry the bound revision, never the mutated source file.
    let recovered = capture.prompts.lock()[1].clone();
    assert!(recovered.contains("# Reviewed fixture\n"));
    assert!(!recovered.contains("mutable lookalike"));
    assert!(recovered.contains("IMPLEMENT_SENTINEL"));
    fresh.prompt("FOLLOWUP_SENTINEL".into());
    assert_eq!(capture.prompts.lock().len(), 2);
    let events = transport.lock().as_ref().unwrap().clone();
    events.send(DriverEvent::TurnStarted).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while capture.prompts.lock().len() < 3 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(capture.prompts.lock().len(), 3);
    // Briefs queued during unconfirmed delivery drain as follow-ups, never
    // as a second copy of the complete input.
    assert!(capture.prompts.lock()[2].contains("FOLLOWUP_SENTINEL"));
    assert!(!capture.prompts.lock()[2].contains("# Reviewed fixture\n"));
    let readiness = backend
        .boss
        .employee(session_id)
        .unwrap()
        .plan_readiness
        .unwrap();
    assert_eq!(
        readiness.phase,
        waku_protocol::boss::PlanReadinessPhase::Delivered
    );
    assert!(readiness.delivered);
    assert!(!backend.boss.employee(session_id).unwrap().expired());
    // A grant update retires this generation instead of reusing its receipt.
    let permissions = waku_protocol::boss::PermissionOverrides {
        computer_use: Some(
            !backend
                .boss
                .employee(session_id)
                .unwrap()
                .permissions
                .computer_use,
        ),
        ..Default::default()
    };
    backend
        .handle_boss_operation(
            None,
            BossOperation::Control {
                session_id,
                action: EmployeeControl::SetPermissions { permissions },
            },
            &source,
        )
        .unwrap();
    assert!(!backend.sessions.lock().contains_key(&session_id));
    fresh.prompt("STALE_BRIEF_SENTINEL".into());
    assert_eq!(capture.prompts.lock().len(), 3);
    backend.shutdown();
    drop(backend);
    remove_tree(root);
}

#[test]
fn plan_delivery_restored_accepted_attempts_do_not_replay_work_or_require_ack() {
    use waku_protocol::boss::PlanReadinessPhase;
    for phase in ["ready", "delivered"] {
        let root = std::env::temp_dir().join(format!("plan-restore-{}", Uuid::new_v4()));
        let (mut backend, session_id) = runtime_generation_launch_fixture(&root, true);
        runtime_generation_configure_launch(&mut backend, &root);
        let plan = boss_plan("plans/restored-bound.md", &[]);
        backend.boss.add_plan(plan.clone()).unwrap();
        let reviewed = review_plan_fixture(&backend, &plan.plan_file);
        backend
            .boss
            .finalize_plan(&plan.plan_file, None, 1, &reviewed)
            .unwrap();
        backend
            .boss
            .set_employee_plan(session_id, Some(Some(plan.plan_file.clone())), None)
            .unwrap();
        let binding = backend
            .boss
            .employee(session_id)
            .unwrap()
            .plan_binding
            .unwrap();
        let capture = Arc::new(CaptureDriver::default());
        let raw = capture.clone();
        backend.runtime_test_start = Some(Arc::new(move |_, _, _| {
            Ok(DriverHandle::from_control(raw.clone()))
        }));
        let source = EventSink::detached();
        let (generation, driver) = backend.ensure_agent_runtime(session_id, &source).unwrap();
        driver.prompt("ACCEPTED_BRIEF_SENTINEL".into());
        let gate = backend.sessions.lock()[&session_id]
            .plan_gate
            .clone()
            .unwrap();
        gate.observe(&DriverEvent::TurnStarted);
        assert!(gate.delivered());
        let storage = dunce::canonicalize(backend.task_store.path().parent().unwrap()).unwrap();
        let directory = storage.join("plan-delivery").join(session_id.to_string());
        let attempt = std::fs::read_to_string(directory.join("current-attempt")).unwrap();
        let record = directory.join(attempt.trim()).join("delivery.json");
        let mut stored: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
        stored["receipt"]["phase"] = phase.into();
        stored["receipt"]["acknowledged"] = false.into();
        // Accepted-phase leftovers cannot become a second execution on restore.
        stored["withheld"] = serde_json::json!([["ACCEPTED_BRIEF_SENTINEL", []]]);
        std::fs::write(&record, serde_json::to_vec(&stored).unwrap()).unwrap();
        drop_detached(backend.remove_runtime(session_id, Some(generation), false));
        let (fresh_generation, fresh) = backend.ensure_agent_runtime(session_id, &source).unwrap();
        assert_ne!(generation, fresh_generation);
        assert_eq!(capture.prompts.lock().len(), 1, "{phase}");
        fresh.prompt("RESTORED_ASSIGNMENT_SENTINEL".into());
        let input = capture.prompts.lock()[1].clone();
        assert!(input.contains("# Reviewed fixture\n"));
        assert!(input.contains("RESTORED_ASSIGNMENT_SENTINEL"));
        assert!(!input.contains("ACCEPTED_BRIEF_SENTINEL"));
        let fresh_gate = backend.sessions.lock()[&session_id]
            .plan_gate
            .clone()
            .unwrap();
        assert!(!fresh_gate.delivered());
        fresh_gate.observe(&DriverEvent::TurnStarted);
        let employee = backend.boss.employee(session_id).unwrap();
        let readiness = employee.plan_readiness.unwrap();
        assert_eq!(employee.plan_binding.as_ref(), Some(&binding));
        assert_eq!(readiness.binding, binding);
        assert_eq!(readiness.phase, PlanReadinessPhase::Delivered);
        assert!(readiness.delivered);
        assert!(!readiness.acknowledged);
        fresh.prompt("FOLLOWUP_SENTINEL".into());
        assert_eq!(capture.prompts.lock().len(), 3);
        assert!(!capture.prompts.lock()[2].contains("# Reviewed fixture\n"));
        backend.shutdown();
        drop(backend);
        remove_tree(root);
    }
}

#[test]
fn plan_delivery_preflight_declares_supported_adapters_and_rejects_guest_modes() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    for (provider, environment, supported) in [
        (
            ProviderKind::Codex,
            crate::model::SessionEnvironment::Local,
            true,
        ),
        (
            ProviderKind::Devin,
            crate::model::SessionEnvironment::Local,
            true,
        ),
        (
            ProviderKind::Claude,
            crate::model::SessionEnvironment::Local,
            false,
        ),
        (
            ProviderKind::Codex,
            crate::model::SessionEnvironment::Sandbox,
            false,
        ),
        (
            ProviderKind::Devin,
            crate::model::SessionEnvironment::Sandbox,
            false,
        ),
        (
            ProviderKind::Codex,
            crate::model::SessionEnvironment::Cloud,
            false,
        ),
        (
            ProviderKind::Devin,
            crate::model::SessionEnvironment::Cloud,
            false,
        ),
    ] {
        let root = std::env::temp_dir().join(format!("plan-delivery-preflight-{}", Uuid::new_v4()));
        let (mut backend, session_id) = runtime_generation_launch_fixture(&root, true);
        runtime_generation_configure_launch(&mut backend, &root);
        let plan = boss_plan("plans/preflight.md", &[]);
        backend.boss.add_plan(plan.clone()).unwrap();
        let reviewed = review_plan_fixture(&backend, &plan.plan_file);
        backend
            .boss
            .finalize_plan(&plan.plan_file, None, 1, &reviewed)
            .unwrap();
        backend
            .boss
            .set_employee_plan(session_id, Some(Some(plan.plan_file)), None)
            .unwrap();
        {
            let mut state = backend.task_state.lock();
            let session = state.session_mut(session_id).unwrap();
            backend.task_store.hydrate(session).unwrap();
            session.provider = provider;
            session.environment = environment;
            state.mark_session_dirty(session_id);
            backend.task_store.save(&mut state).unwrap();
        }
        let mut settings = backend.settings.get();
        settings.provider_binary_overrides.insert(
            provider,
            root.join("controlled-provider").display().to_string(),
        );
        backend.settings.replace(settings).unwrap();
        let starts = Arc::new(AtomicUsize::new(0));
        let launched = starts.clone();
        let transport = Arc::new(Mutex::new(None::<driver::DriverEventSender>));
        let sender = transport.clone();
        backend.runtime_test_start = Some(Arc::new(move |_, _, events| {
            launched.fetch_add(1, Ordering::SeqCst);
            *sender.lock() = Some(events);
            Ok(DriverHandle::from_control(Arc::new(
                CaptureDriver::default(),
            )))
        }));
        let result = backend.ensure_agent_runtime(session_id, &EventSink::detached());
        if supported {
            assert!(result.is_ok(), "{provider:?}: {:?}", result.as_ref().err());
            assert!(backend.sessions.lock()[&session_id].plan_gate.is_some());
            assert_eq!(starts.load(Ordering::SeqCst), 1);
        } else {
            let error = result.err().unwrap().to_string();
            let expected = if environment.is_cloud() {
                "Boss roles require a provider runtime that can reach this daemon"
            } else {
                "plan delivery unsupported"
            };
            assert!(
                error.contains(expected),
                "{provider:?}/{environment:?}: {error}"
            );
            assert_eq!(starts.load(Ordering::SeqCst), 0);
            assert!(!backend.sessions.lock().contains_key(&session_id));
        }
        backend.shutdown();
        drop(backend);
        remove_tree(root);
    }
}

#[test]
fn plan_blocker_receipt_replays_once_without_employee_cli_authentication() {
    use waku_protocol::boss::{
        PlanContractError, PlanFailureKind, PlanReadiness, PlanReadinessPhase,
    };
    let root = std::env::temp_dir().join(format!("plan-blocker-receipt-{}", Uuid::new_v4()));
    let (backend, supervisor, session, _, _) = employee_finish_fixture(&root);
    let plan = boss_plan("plans/blocker-receipt.md", &[]);
    backend.boss.add_plan(plan.clone()).unwrap();
    let reviewed = review_plan_fixture(&backend, &plan.plan_file);
    backend
        .boss
        .finalize_plan(&plan.plan_file, None, 1, &reviewed)
        .unwrap();
    backend
        .boss
        .set_employee_plan(session, Some(Some(plan.plan_file)), None)
        .unwrap();
    let binding = backend
        .boss
        .employee(session)
        .unwrap()
        .plan_binding
        .unwrap();
    let notice = Uuid::new_v4();
    let readiness = PlanReadiness {
        binding: binding.clone(),
        attempt: notice,
        runtime_generation: Uuid::new_v4(),
        phase: PlanReadinessPhase::Blocked,
        delivered: false,
        acknowledged: false,
        failure: Some(PlanContractError {
            kind: PlanFailureKind::RuntimeAuthentication,
            detail: "Runtime authentication failed; location and permissions unknown".into(),
        }),
    };
    backend
        .boss
        .record_plan_readiness(session, readiness.clone(), true)
        .unwrap();
    backend.agent.revoke_session(session);
    backend.deliver_plan_blocker_notifications();
    backend.deliver_plan_blocker_notifications();
    let employee = backend.boss.employee(session).unwrap();
    assert_eq!(employee.plan_blockers.len(), 1);
    assert!(employee.plan_blockers[0].supervisor_notified_at.is_some());
    assert_eq!(employee.plan_readiness.unwrap(), readiness);
    let mut state = backend.task_state.lock();
    let target = state.session_mut(supervisor).unwrap();
    backend.task_store.hydrate(target).unwrap();
    assert_eq!(
        target
            .queued_messages
            .iter()
            .filter(|m| m.id == notice)
            .count()
            + target.messages.iter().filter(|m| m.id == notice).count(),
        1
    );
    drop(state);
    backend
        .summon_scheduler_started
        .store(true, std::sync::atomic::Ordering::Release);
    let retry = waku_protocol::boss::BossOperation::RetryPlanReview {
        session_id: session,
    };
    assert!(
        backend
            .handle_boss_operation(Some(Uuid::new_v4()), retry.clone(), &EventSink::detached())
            .is_err()
    );
    assert_eq!(
        backend
            .boss
            .employee(session)
            .unwrap()
            .plan_readiness
            .as_ref()
            .unwrap()
            .attempt,
        notice
    );
    backend
        .handle_boss_operation(None, retry, &EventSink::detached())
        .unwrap();
    let retried = backend.boss.employee(session).unwrap();
    assert_eq!(
        retried.lifecycle(),
        waku_protocol::boss::EmployeeLifecycle::Queued
    );
    assert_eq!(retried.plan_binding.as_ref(), Some(&binding));
    assert!(retried.plan_readiness.is_none());
    assert_eq!(retried.plan_blockers.len(), 1);
    assert!(!retried.ticket.unwrap().pending_prompts.is_empty());
    backend.shutdown();
    drop(backend);
    remove_tree(root);
}

mod counsel;
mod instruction_pins;
mod plan_acceptance;
mod rotation_oracle;
mod rotation_status;
mod summon_recovery;

mod client_stop;
mod employee_composer;

#[test]
fn boss_prompt_cancels_unsupported_provider_and_preserves_durable_correction() {
    use waku_protocol::boss::{BossOperation, EmployeeControl};
    for parked in [false, true] {
        let root = std::env::temp_dir().join(format!("boss-prompt-fallback-{}", Uuid::new_v4()));
        let (backend, supervisor, employee, _, _) = employee_finish_fixture(&root);
        let capture = Arc::new(CaptureDriver {
            cannot_steer: true,
            ..Default::default()
        });
        backend.sessions.lock().get_mut(&employee).unwrap().driver =
            DriverHandle::from_control(capture.clone());
        backend
            .agent
            .note_driver_event(employee, &DriverEvent::TurnStarted);
        if parked {
            backend
                .agent
                .note_driver_event(employee, &DriverEvent::TurnParked);
        }
        backend
            .handle_boss_operation(
                Some(supervisor),
                BossOperation::Control {
                    session_id: employee,
                    action: EmployeeControl::Prompt {
                        prompt: "correct immediately".into(),
                        delivery: Some(AgentPromptDelivery::Queue),
                    },
                },
                &EventSink::detached(),
            )
            .unwrap();
        assert_eq!(*capture.cancels.lock(), 1);
        assert!(capture.prompts.lock().is_empty());
        assert!(capture.steers.lock().is_empty());
        assert!(backend.agent.take_daemon_interrupt(employee));
        let queued_id = {
            let mut state = backend.task_state.lock();
            let session = state
                .sessions
                .iter_mut()
                .find(|s| s.id == employee)
                .unwrap();
            backend.task_store.hydrate(session).unwrap();
            assert_eq!(session.queued_messages.len(), 1);
            session.queued_messages[0].id
        };
        // Reload the stored document and lose the memory queue, as on restart.
        *backend.task_state.lock() = backend.task_store.load().unwrap();
        backend.agent.remove_queued(employee, queued_id);
        backend.agent.note_driver_event(
            employee,
            &DriverEvent::TurnFinished {
                success: false,
                summary: None,
                summary_i18n: None,
            },
        );
        let driver = DriverHandle::from_control(capture.clone());
        backend
            .drain_agent_queue(employee, &driver, &EventSink::detached())
            .unwrap();
        backend
            .drain_agent_queue(employee, &driver, &EventSink::detached())
            .unwrap();
        assert_eq!(capture.prompts.lock().len(), 1);
        assert!(capture.prompts.lock()[0].contains("correct immediately"));
        assert!(!backend.agent.has_queued(employee));
        let _ = std::fs::remove_dir_all(root);
    }
}

/// `boss projects` exposes the canonical registered catalog — id, name,
/// and path together — and resolves one selector, with unknown and
/// ambiguous selections rejected by a stable code. Employees and other
/// non-authority callers are refused.
#[test]
fn boss_projects_discovery_exposes_canonical_identity() {
    use waku_protocol::projects::{
        ProjectOperation, ProjectSelectionErrorCode, ProjectSelector, ProjectSelectorFields,
    };
    let root = std::env::temp_dir().join(format!("waku-projects-{}", Uuid::new_v4()));
    let project_dir = root.join("alpha");
    std::fs::create_dir_all(&project_dir).unwrap();
    let (backend, supervisor) = surface_test_backend(&root);
    backend.boss.set_session_id(supervisor).unwrap();

    let alpha_path = dunce::canonicalize(&project_dir).unwrap();
    let alpha = Project::from_path(alpha_path.clone());
    let alpha_id = alpha.id;
    let mut adhoc = Project::from_path(root.join("adhoc"));
    adhoc.temporary = true;
    {
        let mut state = backend.task_state.lock();
        state.projects.push(alpha);
        state.projects.push(adhoc);
        backend.task_store.save(&mut state).unwrap();
    }

    let list = |caller| {
        backend.handle_boss_operation(
            caller,
            BossOperation::Projects {
                action: ProjectOperation::List,
            },
            &EventSink::detached(),
        )
    };
    let BossResult::Projects { projects } = list(Some(supervisor)).unwrap() else {
        panic!("projects list returns the catalog")
    };
    let entry = projects.iter().find(|entry| entry.id == alpha_id).unwrap();
    assert_eq!(entry.name, "alpha");
    assert_eq!(entry.path, alpha_path);
    assert!(!entry.temporary);
    assert!(
        projects
            .iter()
            .any(|entry| entry.name == "adhoc" && entry.temporary)
    );
    // The human client (no session) reads the same catalog.
    assert!(list(None).is_ok());

    let resolve = |caller, selector| {
        backend.handle_boss_operation(
            caller,
            BossOperation::Projects {
                action: ProjectOperation::Resolve { selector },
            },
            &EventSink::detached(),
        )
    };
    let BossResult::Project { project } =
        resolve(Some(supervisor), ProjectSelector::Bare("ALPHA".into())).unwrap()
    else {
        panic!("a bare exact name resolves, ignoring ASCII case")
    };
    assert_eq!(project.id, alpha_id);
    let BossResult::Project { project } = resolve(
        Some(supervisor),
        ProjectSelector::Kinded(ProjectSelectorFields {
            path: Some(project_dir.to_string_lossy().into_owned()),
            ..Default::default()
        }),
    )
    .unwrap() else {
        panic!("an absolute registered root resolves")
    };
    assert_eq!(project.id, alpha_id);
    let BossResult::Project { project } = resolve(
        Some(supervisor),
        ProjectSelector::Bare(alpha_id.to_string()),
    )
    .unwrap() else {
        panic!("a bare UUID resolves as an id")
    };
    assert_eq!(project.id, alpha_id);

    // Unknown, ambiguous, and temporary selections reject with their
    // stable codes — distinguishable by machine, actionable for humans.
    let BossResult::ProjectRejected { error } = resolve(
        Some(supervisor),
        ProjectSelector::Bare("no-such-project".into()),
    )
    .unwrap() else {
        panic!("an unknown name rejects")
    };
    assert_eq!(error.code, ProjectSelectionErrorCode::ProjectUnknown);
    assert!(error.step.is_none());
    let BossResult::ProjectRejected { error } = resolve(
        Some(supervisor),
        ProjectSelector::Kinded(ProjectSelectorFields {
            name: Some("adhoc".into()),
            ..Default::default()
        }),
    )
    .unwrap() else {
        panic!("a temporary name rejects")
    };
    assert_eq!(error.code, ProjectSelectionErrorCode::ProjectTemporary);
    assert_eq!(error.candidates.len(), 1);

    // A second registration sharing the name turns resolution ambiguous;
    // the candidates carry enough identity to correct the selection.
    let other = Project::from_path(root.join("alpha-sibling"));
    {
        let mut state = backend.task_state.lock();
        state.projects.push({
            let mut other = other;
            other.name = "ALPHA".into();
            other
        });
        backend.task_store.save(&mut state).unwrap();
    }
    let BossResult::ProjectRejected { error } =
        resolve(Some(supervisor), ProjectSelector::Bare("alpha".into())).unwrap()
    else {
        panic!("a duplicated name rejects as ambiguous")
    };
    assert_eq!(error.code, ProjectSelectionErrorCode::ProjectAmbiguous);
    assert_eq!(error.candidates.len(), 2);
    // The id selection still reaches the record directly.
    assert!(
        resolve(
            Some(supervisor),
            ProjectSelector::Bare(alpha_id.to_string())
        )
        .is_ok()
    );

    // Non-authority callers — employees included — are refused discovery.
    assert!(list(Some(Uuid::new_v4())).is_err());
    assert!(resolve(Some(Uuid::new_v4()), ProjectSelector::Bare("alpha".into())).is_err());

    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn html_wireframe_comments_validate_task_identity_and_survive_removed_anchors() {
    use waku_protocol::wireframe_comments::WireframeCommentOperation as Op;
    let root = std::env::temp_dir().join(format!("waku-wireframe-comments-{}", Uuid::new_v4()));
    let (backend, task, _) = read_scope_test_backend(&root);
    let mut settings = backend.settings.get();
    settings.wireframes_experiment_enabled = true;
    backend.settings.replace(settings).unwrap();
    let source = include_str!("../../../waku-protocol/tests/fixtures/tasks.wireframe.html");
    let path = "design.wireframe.html";
    std::fs::write(root.join("repo").join(path), source).unwrap();
    assert!(matches!(
        backend
            .agent_wireframe(Some(task), path, &EventSink::detached())
            .unwrap(),
        ResponsePayload::Ack
    ));
    let add = || Op::Add {
        screen: "tasks".into(),
        anchor: Some("task-sidebar".into()),
        body: "Keep this visible".into(),
        key: "sidebar-v1".into(),
    };
    assert!(
        backend
            .wireframe_comments(Some(task), Uuid::new_v4(), path, None, None, add())
            .is_err()
    );
    assert!(
        backend
            .wireframe_comments(None, task, path, Some("wrong-document"), None, add())
            .is_err()
    );
    assert!(
        backend
            .wireframe_comments(None, task, path, None, Some("stale-preview"), add())
            .is_err()
    );
    let page = match backend
        .wireframe_comments(Some(task), task, path, Some("task-review"), None, add())
        .unwrap()
    {
        ResponsePayload::WireframeComments { page } => page,
        _ => panic!("expected discussion"),
    };
    let thread = &page.threads[0];
    assert_eq!(thread.messages[0].author_id, format!("agent:{task}"));
    assert_eq!(thread.label, "Task navigation");
    std::fs::write(root.join("repo/copy.wireframe.html"), source).unwrap();
    assert!(
        backend
            .wireframe_comments(
                None,
                task,
                "copy.wireframe.html",
                None,
                None,
                Op::List { offset: 0 }
            )
            .is_err()
    );
    std::fs::write(
        root.join("repo").join(path),
        source.replace(
            "data-wireframe-id=\"task-sidebar\"",
            "data-wireframe-id=\"renamed-sidebar\"",
        ),
    )
    .unwrap();
    // An accepted creation can be retried after the design removes its anchor.
    assert!(
        backend
            .wireframe_comments(Some(task), task, path, None, Some("older-revision"), add())
            .is_ok()
    );
    let page = match backend
        .wireframe_comments(
            None,
            task,
            path,
            None,
            None,
            Op::Reply {
                thread: thread.id,
                body: "Keep the comment after redesign".into(),
                key: "reply-v1".into(),
            },
        )
        .unwrap()
    {
        ResponsePayload::WireframeComments { page } => page,
        _ => panic!("expected discussion"),
    };
    assert_eq!(page.threads[0].anchor.as_deref(), Some("task-sidebar"));
    assert_eq!(page.threads[0].messages.len(), 2);
    assert_eq!(page.threads[0].messages[1].author_id, "user");
    assert!(!page.threads[0].resolved);
    backend
        .boss
        .add_plan(waku_protocol::boss::BossPlan {
            id: Uuid::new_v4(),
            session_id: task,
            plan_file: "plans/proposal.md".into(),
            idea: "Review".into(),
            approved_revisions: Vec::new(),
            finalized_at: None,
            items: Vec::new(),
            outcome: None,
            history: Vec::new(),
        })
        .unwrap();
    let planning_root = backend.boss.workspace(task).unwrap();
    std::fs::create_dir_all(planning_root.join("plans")).unwrap();
    std::fs::write(planning_root.join("plans/proposal.wireframe.html"), source).unwrap();
    assert!(matches!(
        backend
            .agent_wireframe(
                Some(task),
                "plans/proposal.wireframe.html",
                &EventSink::detached()
            )
            .unwrap(),
        ResponsePayload::Ack
    ));
    drop(backend);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn task_wireframes_require_opt_in_valid_documents_and_workspace_containment() {
    let root = std::env::temp_dir().join(format!("waku-wireframe-{}", Uuid::new_v4()));
    let (backend, task, _) = read_scope_test_backend(&root);
    let sink = EventSink::detached();
    let valid = r#"{"version":1,"name":"Example","screens":[{"name":"Main","width":800,"height":600,"root":{"type":"text","text":"Hello"}}]}"#;
    std::fs::write(root.join("repo/design.wireframe.json"), valid).unwrap();
    let mut settings = backend.settings.get();
    settings.wireframes_experiment_enabled = false;
    backend.settings.replace(settings.clone()).unwrap();
    assert!(
        backend
            .agent_wireframe(Some(task), "design.wireframe.json", &sink)
            .is_err()
    );
    settings.wireframes_experiment_enabled = true;
    backend.settings.replace(settings).unwrap();
    assert!(
        backend
            .agent_wireframe(None, "design.wireframe.json", &sink)
            .is_err()
    );
    assert!(matches!(
        backend
            .agent_wireframe(Some(task), "design.wireframe.json", &sink)
            .unwrap(),
        ResponsePayload::Ack
    ));
    std::fs::write(root.join("outside.wireframe.json"), valid).unwrap();
    assert!(
        backend
            .agent_wireframe(Some(task), "../outside.wireframe.json", &sink)
            .is_err()
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            root.join("outside.wireframe.json"),
            root.join("repo/link.wireframe.json"),
        )
        .unwrap();
        assert!(
            backend
                .agent_wireframe(Some(task), "link.wireframe.json", &sink)
                .is_err()
        );
    }
    std::fs::write(root.join("repo/design.wireframe.json"), "{}").unwrap();
    assert!(
        backend
            .agent_wireframe(Some(task), "design.wireframe.json", &sink)
            .is_err()
    );
    std::fs::write(
        root.join("repo/design.wireframe.json"),
        vec![b' '; 1_048_577],
    )
    .unwrap();
    assert!(
        backend
            .agent_wireframe(Some(task), "design.wireframe.json", &sink)
            .is_err()
    );
    drop(backend);
    remove_tree(root);
}

#[path = "tests/audit_regressions.rs"]
mod audit_regressions;

#[test]
fn worktree_moves_survive_stale_saves_and_reload() {
    use waku_protocol::task_metadata::{TaskMetadataEdit, TaskMetadataUpdate};
    let root = std::env::temp_dir().join(format!("task-worktree-move-{}", Uuid::new_v4()));
    let (backend, id) = surface_test_backend(&root);
    let original = backend.task_store.load_session_detail(id).unwrap().unwrap();
    let workspace = SessionWorkspace::Worktree {
        path: root.join("worktree"),
        name: "worktree".into(),
        branch: None,
        base_branch: None,
        adopted_by: None,
        borrowed: false,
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
    let edit = TaskMetadataEdit::Workspace {
        workspace: workspace.clone(),
        moved_from: Some(root.join("repo")),
    };
    let move_request = || Command::UpdateTaskMetadata {
        updates: vec![TaskMetadataUpdate {
            session_id: id,
            edit: edit.clone(),
        }],
    };
    backend
        .task_state
        .lock()
        .sessions
        .iter_mut()
        .find(|s| s.id == id)
        .unwrap()
        .status = SessionStatus::Working;
    assert!(
        request(move_request())
            .unwrap_err()
            .to_string()
            .contains("busy")
    );
    backend
        .task_state
        .lock()
        .sessions
        .iter_mut()
        .find(|s| s.id == id)
        .unwrap()
        .status = SessionStatus::Idle;
    // Moving from a list row must hydrate and preserve the existing transcript.
    assert!(
        !backend
            .task_state
            .lock()
            .sessions
            .iter()
            .find(|s| s.id == id)
            .unwrap()
            .detail_loaded
    );
    let ResponsePayload::TaskStateSaved { sessions } = request(move_request()).unwrap() else {
        panic!("missing move acknowledgement");
    };
    assert_eq!(sessions[0].workspace, workspace);
    assert_eq!(
        sessions[0].metadata_revision,
        original.metadata_revision + 1
    );

    // Delayed full and list saves can be newer by wall clock and still carry
    // the checkout from before the move. Neither may revert the confirmed move.
    for mut stale in [original.clone(), original.list_projection()] {
        stale.updated_at = crate::model::unix_time() + 60;
        request(Command::SaveTaskState {
            projects: Vec::new(),
            live_session_ids: vec![id],
            sessions: vec![stale],
            session_tails: Vec::new(),
        })
        .unwrap();
        let stored = backend.task_store.load_session_detail(id).unwrap().unwrap();
        assert_eq!(stored.workspace, workspace);
        assert_eq!(stored.workspace_moved_from, Some(root.join("repo")));
        assert_eq!(
            serde_json::to_value(&stored.messages).unwrap(),
            serde_json::to_value(&original.messages).unwrap()
        );
    }

    // A branch change and a later base change can both start from a
    // freshly loaded catalog, before any client has hydrated this task.
    let mut workspace = workspace;
    for base in [None, Some("main")] {
        *backend.task_state.lock() = backend.task_store.load().unwrap();
        let SessionWorkspace::Worktree {
            branch,
            base_branch,
            ..
        } = &mut workspace
        else {
            unreachable!()
        };
        *branch = Some("topic".into());
        *base_branch = base.map(String::from);
        request(Command::UpdateTaskMetadata {
            updates: vec![TaskMetadataUpdate {
                session_id: id,
                edit: TaskMetadataEdit::Workspace {
                    workspace: workspace.clone(),
                    moved_from: None,
                },
            }],
        })
        .unwrap();
        let stored = backend.task_store.load_session_detail(id).unwrap().unwrap();
        assert_eq!(stored.workspace, workspace);
        assert_eq!(stored.workspace_moved_from, Some(root.join("repo")));
    }

    // Stable-runtime merges preserve transcript ownership while consuming the
    // one-shot move notice after the first prompt in the new workspace.
    let mut stored = backend.task_store.load_session_detail(id).unwrap().unwrap();
    let mut consumed = stored.clone();
    assert!(consumed.take_workspace_move_notice().is_some());
    merge_stale_session_metadata(&mut stored, consumed);
    assert!(stored.workspace_moved_from.is_none());
    assert_eq!(stored.workspace, workspace);
    drop(backend);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn checked_auto_title_preserves_stable_history_and_rejects_late_results() {
    use waku_protocol::task_metadata::{TaskMetadataEdit, TaskMetadataUpdate};

    let root = std::env::temp_dir().join(format!("auto-title-{}", Uuid::new_v4()));
    let (backend, id) = surface_test_backend(&root);
    let link =
        crate::persistence::StableLinkRow::admit("title", id, Uuid::new_v4(), Uuid::new_v4());
    backend.task_store.stable_link_save(&link).unwrap();
    let original = backend.task_store.load_session_detail(id).unwrap().unwrap();
    let turn_id = original.turns.last().unwrap().id;
    let rewrite =
        |turn_id, metadata_revision, expected_auto_title| TaskMetadataEdit::RewriteAutoTitle {
            metadata_revision,
            history_generation: original.history_generation,
            turn_id,
            expected_auto_title,
            title: "Reviewed title".into(),
        };
    let request = |edit, agent| {
        backend.handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id: Uuid::nil(),
                runtime_id: Uuid::nil(),
                command: Command::UpdateTaskMetadata {
                    updates: vec![TaskMetadataUpdate {
                        session_id: id,
                        edit,
                    }],
                },
            },
            EventSink::detached(),
            agent,
        )
    };
    let review = rewrite(
        turn_id,
        original.metadata_revision,
        original.auto_title.clone(),
    );
    assert!(request(review.clone(), Some(id)).is_err());
    assert!(
        request(
            rewrite(
                Uuid::new_v4(),
                original.metadata_revision,
                original.auto_title.clone()
            ),
            None
        )
        .is_err()
    );
    assert!(
        request(
            rewrite(turn_id, original.metadata_revision, Some("Other".into())),
            None
        )
        .is_err()
    );
    let ResponsePayload::TaskStateSaved { sessions } = request(review.clone(), None).unwrap()
    else {
        panic!("expected automatic title acknowledgement");
    };
    assert_eq!(sessions[0].auto_title.as_deref(), Some("Reviewed title"));
    assert_eq!(
        sessions[0].metadata_revision,
        original.metadata_revision + 1
    );
    assert!(request(review.clone(), None).is_err());
    let mut restored = backend.task_store.load().unwrap();
    let saved = restored.sessions.iter_mut().find(|s| s.id == id).unwrap();
    backend.task_store.hydrate(saved).unwrap();
    assert_eq!(saved.title, AgentSession::DEFAULT_TITLE);
    assert_eq!(saved.auto_title.as_deref(), Some("Reviewed title"));
    assert!(!saved.auto_title_is_prompt);
    assert_eq!(saved.messages[0].content, "seed");
    assert_eq!(saved.turns.last().unwrap().id, turn_id);
    assert_eq!(backend.task_store.stable_link(id).unwrap(), Some(link));
    request(
        TaskMetadataEdit::Rename {
            title: "Manual".into(),
        },
        None,
    )
    .unwrap();
    assert!(request(review, None).is_err());
    assert_eq!(backend.task_state.lock().sessions[0].title, "Manual");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn task_metadata_edits_survive_stale_saves_and_reload() {
    use waku_protocol::task_metadata::{TaskMetadataEdit, TaskMetadataUpdate};
    let root = std::env::temp_dir().join(format!("task-metadata-{}", Uuid::new_v4()));
    let (backend, _) = surface_test_backend(&root);
    let mut original = {
        let state = backend.task_state.lock();
        AgentSession::new(state.projects[0].id, ProviderKind::Codex)
    };
    original.begin_turn("Keep this transcript");
    let id = original.id;
    let mut sibling = original.clone();
    sibling.id = Uuid::new_v4();
    let sibling_id = sibling.id;
    {
        let mut state = backend.task_state.lock();
        state.sessions.push(original.clone());
        state.sessions.push(sibling);
        state.mark_session_dirty(id);
        state.mark_session_dirty(sibling_id);
        backend.task_store.save(&mut state).unwrap();
    }
    let request = |command| {
        backend
            .handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id: Uuid::nil(),
                    runtime_id: Uuid::nil(),
                    command,
                },
                EventSink::detached(),
                None,
            )
            .unwrap()
    };
    let edits = [
        TaskMetadataEdit::Placement {
            pinned_at: Some(10),
            dormant_at: None,
            dormant_exempt_until: None,
        },
        TaskMetadataEdit::Rename {
            title: "Human name".into(),
        },
        TaskMetadataEdit::Archive {
            archived_at: Some(10),
        },
        TaskMetadataEdit::Archive { archived_at: None },
        TaskMetadataEdit::Placement {
            dormant_at: Some(10),
            dormant_exempt_until: None,
            pinned_at: None,
        },
        TaskMetadataEdit::Placement {
            dormant_at: None,
            dormant_exempt_until: Some(20),
            pinned_at: None,
        },
        TaskMetadataEdit::Placement {
            pinned_at: Some(30),
            dormant_at: None,
            dormant_exempt_until: Some(20),
        },
        TaskMetadataEdit::Placement {
            pinned_at: None,
            dormant_at: None,
            dormant_exempt_until: Some(20),
        },
    ];
    let mut expected = original.clone();
    for (index, edit) in edits.into_iter().enumerate() {
        edit.apply(&mut expected);
        let mut updates = vec![TaskMetadataUpdate {
            session_id: id,
            edit,
        }];
        if index == 0 {
            updates.push(TaskMetadataUpdate {
                session_id: sibling_id,
                edit: TaskMetadataEdit::Rename {
                    title: "Batch name".into(),
                },
            });
        }
        let ResponsePayload::TaskStateSaved { sessions } =
            request(Command::UpdateTaskMetadata { updates })
        else {
            panic!("missing metadata acknowledgement");
        };
        let saved = sessions.iter().find(|s| s.id == id).unwrap();
        if expected.dormant_at.is_some() {
            assert!(saved.dormant_at.is_some_and(|at| at >= saved.updated_at));
            expected.dormant_at = saved.dormant_at;
        }
        assert_eq!(saved.metadata_revision, index as u64 + 1);
        // A stale save can have a newer wall-clock timestamp, and can be
        // either a full transcript or a list-only projection.
        let mut stale = if index % 2 == 0 {
            original.clone()
        } else {
            original.list_projection()
        };
        stale.updated_at = saved.updated_at + 100;
        request(Command::SaveTaskState {
            projects: Vec::new(),
            live_session_ids: vec![id],
            sessions: vec![stale],
            session_tails: Vec::new(),
        });
        let mut restored = backend.task_store.load().unwrap();
        let stored = restored
            .sessions
            .iter_mut()
            .find(|session| session.id == id)
            .unwrap();
        backend.task_store.hydrate(stored).unwrap();
        assert_eq!(stored.metadata_revision, saved.metadata_revision);
        assert_eq!(stored.title, expected.title);
        assert_eq!(stored.pinned_at, expected.pinned_at);
        assert_eq!(stored.archived_at, expected.archived_at);
        assert_eq!(stored.dormant_at, expected.dormant_at);
        if let Some(at) = stored.dormant_at {
            assert!(
                at >= stored.updated_at,
                "stale saves must not wake a swept task"
            );
        }
        assert_eq!(stored.dormant_exempt_until, expected.dormant_exempt_until);
        assert_eq!(stored.messages.len(), original.messages.len());
        assert_eq!(stored.messages[0].content, original.messages[0].content);
    }
    let restored = backend.task_store.load().unwrap();
    let row = restored
        .sessions
        .iter()
        .find(|session| session.id == id)
        .unwrap();
    assert!(!row.detail_loaded);
    assert_eq!(row.metadata_revision, 8);
    assert_eq!(row.title, "Human name");
    assert_eq!(row.pinned_at, None);
    let sibling = restored
        .sessions
        .iter()
        .find(|session| session.id == sibling_id)
        .unwrap();
    assert_eq!(sibling.title, "Batch name");
    assert_eq!(sibling.metadata_revision, 1);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn task_metadata_incognito_adoption_keeps_the_client_high_water() {
    use waku_protocol::task_metadata::{TaskMetadataEdit, TaskMetadataUpdate};
    let root = std::env::temp_dir().join(format!("metadata-incognito-{}", Uuid::new_v4()));
    let (backend, _) = surface_test_backend(&root);
    let project = backend.task_state.lock().projects[0].id;
    let mut task = AgentSession::new(project, ProviderKind::Codex);
    task.begin_turn("Private task");
    task.incognito = true;
    task.metadata_revision = 17;
    let id = task.id;
    let request = |command| {
        backend
            .handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id: Uuid::nil(),
                    runtime_id: Uuid::nil(),
                    command,
                },
                EventSink::detached(),
                None,
            )
            .unwrap()
    };
    let ResponsePayload::TaskStateSaved { sessions } = request(Command::SaveTaskState {
        projects: Vec::new(),
        live_session_ids: vec![id],
        sessions: vec![task],
        session_tails: Vec::new(),
    }) else {
        panic!("missing adoption acknowledgement");
    };
    assert_eq!(sessions[0].metadata_revision, 17);
    let ResponsePayload::TaskStateSaved { sessions } = request(Command::UpdateTaskMetadata {
        updates: vec![TaskMetadataUpdate {
            session_id: id,
            edit: TaskMetadataEdit::Rename {
                title: "Private name".into(),
            },
        }],
    }) else {
        panic!("missing metadata acknowledgement");
    };
    assert_eq!(sessions[0].metadata_revision, 18);
    assert_eq!(sessions[0].title, "Private name");
    assert!(
        !backend
            .task_store
            .load()
            .unwrap()
            .sessions
            .iter()
            .any(|session| session.id == id)
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn idle_shutdown_public_startup_fence_and_failed_launch_release() {
    let root = std::env::temp_dir().join(format!("idle-startup-{}", Uuid::new_v4()));
    let (mut backend, session) = surface_test_backend(&root);
    runtime_generation_configure_launch(&mut backend, &root);
    let (entered, wait_entered) = crossbeam_channel::bounded(1);
    let (release, wait_release) = crossbeam_channel::bounded(1);
    backend.runtime_test_start = Some(Arc::new(move |_, _, _| {
        entered.send(()).unwrap();
        wait_release.recv().unwrap();
        anyhow::bail!("controlled startup failure")
    }));
    let backend = Arc::new(backend);
    let owner = Uuid::new_v4();
    let starter = {
        let backend = backend.clone();
        std::thread::spawn(move || {
            runtime_generation_start(
                &backend,
                session,
                Uuid::new_v4(),
                &EventSink::detached(),
                false,
            )
        })
    };
    wait_entered
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert!(
        backend.sessions.lock().is_empty(),
        "startup is not yet published"
    );
    assert!(
        backend
            .prepare_idle_shutdown(owner, Uuid::new_v4())
            .is_none()
    );
    release.send(()).unwrap();
    assert!(starter.join().unwrap().is_err());
    // Construction also stages packaged resources on an owned worker. A
    // failed provider start must release its own permit, while that worker
    // remains legitimately busy until its copy finishes.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let fence = loop {
        if let Some(fence) = backend.prepare_idle_shutdown(owner, Uuid::new_v4()) {
            break fence;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "failed startup did not release admission; sessions={:?}",
            backend
                .task_state
                .lock()
                .sessions
                .iter()
                .map(|s| (s.status, s.active_turn_id(), s.queued_messages.len()))
                .collect::<Vec<_>>()
        );
        std::thread::yield_now();
    };
    assert!(
        backend
            .handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id: session,
                    runtime_id: Uuid::nil(),
                    command: Command::GetSettings,
                },
                EventSink::detached(),
                None
            )
            .is_err()
    );
    backend.disconnect_idle_shutdown(owner);
    assert!(!backend.commit_idle_shutdown(owner, fence, &|| panic!("stale fence")));
    assert!(
        backend
            .handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id: session,
                    runtime_id: Uuid::nil(),
                    command: Command::GetSettings,
                },
                EventSink::detached(),
                None
            )
            .is_ok()
    );
    drop(backend);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn idle_shutdown_public_close_waits_for_detached_forwarder() {
    let root = std::env::temp_dir().join(format!("idle-closing-{}", Uuid::new_v4()));
    let (mut backend, session) = surface_test_backend(&root);
    runtime_generation_configure_launch(&mut backend, &root);
    backend.runtime_test_start = Some(Arc::new(|_, _, _| {
        Ok(DriverHandle::from_control(Arc::new(
            CaptureDriver::default(),
        )))
    }));
    let (release, wait_release) = crossbeam_channel::bounded(1);
    let (done, wait_done) = crossbeam_channel::bounded(1);
    backend.runtime_test_forward = Some(Arc::new(move |name, forward| {
        let wait_release = wait_release.clone();
        let done = done.clone();
        std::thread::Builder::new().name(name).spawn(move || {
            wait_release.recv().unwrap();
            forward();
            done.send(()).unwrap();
        })
    }));
    let runtime = runtime_generation_start(
        &backend,
        session,
        Uuid::new_v4(),
        &EventSink::detached(),
        false,
    )
    .unwrap();
    backend
        .handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id: session,
                runtime_id: runtime,
                command: Command::CloseSession,
            },
            EventSink::detached(),
            None,
        )
        .unwrap();
    assert!(backend.sessions.lock().is_empty());
    let owner = Uuid::new_v4();
    assert!(
        backend
            .prepare_idle_shutdown(owner, Uuid::new_v4())
            .is_none()
    );
    release.send(()).unwrap();
    wait_done
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let fence = loop {
        if let Some(fence) = backend.prepare_idle_shutdown(owner, Uuid::new_v4()) {
            break fence;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "closing runtime retained admission"
        );
        std::thread::yield_now();
    };
    backend.release_idle_shutdown(owner, fence);
    drop(backend);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn boss_database_survives_daemon_restart_and_ignores_legacy_backups() {
    let root = std::env::temp_dir().join(format!("boss-database-daemon-{}", Uuid::new_v4()));
    let settings = DaemonSettingsStore::open(root.join("settings.json")).unwrap();
    let mut document = settings.get();
    document.boss_experiment_enabled = true;
    settings.replace(document).unwrap();
    let (backend, session) = surface_test_backend(&root);
    backend.boss.set_session_id(session).unwrap();
    assert!(!root.join("boss/boss.json").exists());
    drop(backend);
    std::fs::write(root.join("boss/boss.json"), "stale backup").unwrap();
    let backend = WakuBackend::new(
        DaemonSettingsStore::open(root.join("settings.json")).unwrap(),
        StateStore::daemon(root.join("app.db")),
    )
    .unwrap();
    assert!(backend.boss.is_active());
    assert_eq!(backend.boss.document().session_id, Some(session));
    backend.boss.deactivate();
    backend.boss.activate().unwrap();
    assert_eq!(backend.boss.document().session_id, Some(session));
    drop(backend);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn task_views_ordinary_runtime_records_output_without_a_desktop_observer() {
    let root = std::env::temp_dir().join(format!("task-unobserved-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let runtime_id = Uuid::new_v4();
    let driver = DriverHandle::from_control(Arc::new(IdleDriver));
    backend.sessions.lock().insert(
        session_id,
        RuntimeEntry {
            mode: Default::default(),
            _admission: None,
            plan_gate: None,
            runtime_id,
            driver: driver.clone(),
            stable: None,
            last_active: std::time::Instant::now(),
            resumable: true,
            computer_use_available: false,
            provider: ProviderKind::Claude,
            cwd: root.clone(),
        },
    );
    let turn_id = Uuid::new_v4();
    let (tx, rx) = crossbeam_channel::unbounded();
    for event in [
        DriverEvent::PromptSubmitted {
            message: "hidden prompt".into(),
            turn_id,
            message_id: Uuid::new_v4(),
            sent_by_task: None,
            hidden: false,
            report_trigger: None,
            reference_context: None,
        },
        DriverEvent::TurnStarted,
        DriverEvent::ReasoningDelta("hidden reasoning".into()),
        DriverEvent::TextDelta("hidden ".into()),
        DriverEvent::TextDelta("answer".into()),
        DriverEvent::TurnFinished {
            success: true,
            summary: None,
            summary_i18n: None,
        },
    ] {
        tx.send(event).unwrap();
    }
    drop(tx);
    forward_driver_events(
        session_id,
        runtime_id,
        rx,
        EventSink::detached().begin_session_runtime(session_id, runtime_id),
        driver,
        backend.agent.clone(),
        backend.task_state.clone(),
        backend.task_store.clone(),
        backend.sessions.clone(),
        backend.runtime_lifecycles.clone(),
        backend.automations.clone(),
        backend.boss.clone(),
        backend.auto_prompts.clone(),
        backend.repo_maps.clone(),
        root.clone(),
    );
    let mut restored = backend.task_store.load().unwrap();
    let session = restored
        .sessions
        .iter_mut()
        .find(|s| s.id == session_id)
        .unwrap();
    backend.task_store.hydrate(session).unwrap();
    assert!(
        session
            .messages
            .iter()
            .any(|m| m.content == "hidden answer")
    );
    assert!(
        session
            .transcript_blocks
            .iter()
            .flat_map(|b| &b.activities)
            .any(|a| a
                .reasoning
                .as_ref()
                .is_some_and(|r| r.content == "hidden reasoning"))
    );
    assert_eq!(session.turns.last().unwrap().id, turn_id);
    assert_eq!(session.turns.last().unwrap().status, TurnStatus::Completed);
    assert!(session.messages.iter().all(|m| !m.streaming));
    drop(backend);
    std::fs::remove_dir_all(root).unwrap();
}

#[path = "tests/task_views.rs"]
mod task_views;

#[path = "tests/scratch.rs"]
mod scratch;

#[path = "tests/configured_prompts.rs"]
mod configured_prompts;

mod stable_configuration_stop;

#[test]
fn lost_turn_settlement_checks_runtime_and_task_identity() {
    let root = std::env::temp_dir().join(format!("waku-lost-turn-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let (turn_id, history, revision) = {
        let mut state = backend.task_state.lock();
        let session = state.session_mut(session_id).unwrap();
        backend.task_store.hydrate(session).unwrap();
        session.begin_turn("in progress");
        session.status = crate::model::SessionStatus::Working;
        let result = (
            session.turns.last().unwrap().id,
            session.history_generation,
            session.metadata_revision,
        );
        state.mark_session_dirty(session_id);
        backend.task_store.save(&mut state).unwrap();
        result
    };
    let settle = |turn, generation, metadata| {
        backend.handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id,
                runtime_id: Uuid::nil(),
                command: Command::SettleLostTurn {
                    turn_id: turn,
                    history_generation: generation,
                    metadata_revision: metadata,
                    resume_planned: false,
                },
            },
            EventSink::detached(),
            None,
        )
    };
    assert!(settle(Uuid::new_v4(), history, revision).is_err());
    assert!(settle(turn_id, history + 1, revision).is_err());
    assert!(settle(turn_id, history, revision + 1).is_err());
    let reservation = Backend::reserve_runtime_start_if_absent(&backend, session_id).unwrap();
    assert!(settle(turn_id, history, revision).is_err());
    drop(reservation);
    let runtime = Uuid::new_v4();
    let capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        session_id,
        runtime_generation_entry(runtime, capture.clone(), &root),
    );
    assert!(settle(turn_id, history, revision).is_err());
    assert_eq!(backend.sessions.lock()[&session_id].runtime_id, runtime);
    backend.sessions.lock().remove(&session_id);
    let ResponsePayload::Session {
        session: Some(session),
    } = settle(turn_id, history, revision).unwrap()
    else {
        panic!("expected settled task")
    };
    assert_eq!(session.status, crate::model::SessionStatus::Idle);
    assert_eq!(
        session.turns.last().unwrap().status,
        crate::model::TurnStatus::Interrupted
    );
    assert_eq!(
        session.turns.last().unwrap().interruption,
        Some(crate::model::TurnInterruption::Daemon)
    );
    assert!(settle(turn_id, history, revision).is_err());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn lost_turn_settlement_records_resuming_notice_only_for_confirmed_provider_turns() {
    let root = std::env::temp_dir().join(format!("waku-resume-notice-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let (turn_id, history, revision) = {
        let mut state = backend.task_state.lock();
        let task = state.session_mut(session_id).unwrap();
        backend.task_store.hydrate(task).unwrap();
        task.provider_cursor = Some(ProviderResumeCursor::Codex {
            thread_id: "thread".into(),
        });
        task.begin_turn("previous prompt");
        task.mark_active_turn_provider_started();
        task.status = crate::model::SessionStatus::Working;
        let identity = (
            task.turns.last().unwrap().id,
            task.history_generation,
            task.metadata_revision,
        );
        state.mark_session_dirty(session_id);
        backend.task_store.save(&mut state).unwrap();
        identity
    };
    let response = backend
        .handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id,
                runtime_id: Uuid::nil(),
                command: Command::SettleLostTurn {
                    turn_id,
                    history_generation: history,
                    metadata_revision: revision,
                    resume_planned: true,
                },
            },
            EventSink::detached(),
            None,
        )
        .unwrap();
    let ResponsePayload::Session {
        session: Some(session),
    } = response
    else {
        panic!("expected task")
    };
    assert_eq!(
        session.messages.last().unwrap().content,
        crate::tr!("session.daemon_restarted_resuming")
    );
    let (unconfirmed, count) = {
        let mut state = backend.task_state.lock();
        let task = state.session_mut(session_id).unwrap();
        task.begin_turn("not yet delivered");
        task.status = crate::model::SessionStatus::Connecting;
        let result = (task.turns.last().unwrap().id, task.messages.len());
        state.mark_session_dirty(session_id);
        backend.task_store.save(&mut state).unwrap();
        result
    };
    let response = backend
        .handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id,
                runtime_id: Uuid::nil(),
                command: Command::SettleLostTurn {
                    turn_id: unconfirmed,
                    history_generation: history,
                    metadata_revision: revision,
                    resume_planned: true,
                },
            },
            EventSink::detached(),
            None,
        )
        .unwrap();
    let ResponsePayload::Session {
        session: Some(session),
    } = response
    else {
        panic!("expected task")
    };
    assert_eq!(session.messages.len(), count);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn stop_lost_turn_fences_recovery_and_preserves_user_attribution() {
    for settled_first in [false, true] {
        let root = std::env::temp_dir().join(format!("waku-stop-lost-{}", Uuid::new_v4()));
        let (backend, session_id) = surface_test_backend(&root);
        let (turn_id, history, revision) = {
            let mut state = backend.task_state.lock();
            let task = state.session_mut(session_id).unwrap();
            backend.task_store.hydrate(task).unwrap();
            task.begin_turn("in progress");
            task.status = crate::model::SessionStatus::Working;
            let identity = (
                task.turns.last().unwrap().id,
                task.history_generation,
                task.metadata_revision,
            );
            state.mark_session_dirty(session_id);
            backend.task_store.save(&mut state).unwrap();
            identity
        };
        let command = || Command::StopLostTurn {
            turn_id,
            history_generation: history,
            metadata_revision: revision,
        };
        let call = |command| {
            backend.handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id,
                    runtime_id: Uuid::nil(),
                    command,
                },
                EventSink::detached(),
                None,
            )
        };
        if settled_first {
            call(Command::SettleLostTurn {
                turn_id,
                history_generation: history,
                metadata_revision: revision,
                resume_planned: false,
            })
            .unwrap();
        }
        let reservation = Backend::reserve_runtime_start_if_absent(&backend, session_id).unwrap();
        assert!(call(command()).is_err());
        assert!(!backend.agent.user_stopped(session_id));
        drop(reservation);
        let runtime = Uuid::new_v4();
        let capture = Arc::new(CaptureDriver::default());
        backend.sessions.lock().insert(
            session_id,
            runtime_generation_entry(runtime, capture, &root),
        );
        assert!(call(command()).is_err());
        assert!(!backend.agent.user_stopped(session_id));
        backend.sessions.lock().remove(&session_id);
        assert!(
            call(Command::StopLostTurn {
                turn_id: Uuid::new_v4(),
                history_generation: history,
                metadata_revision: revision
            })
            .is_err()
        );
        let ResponsePayload::Session {
            session: Some(session),
        } = call(command()).unwrap()
        else {
            panic!("expected stopped task")
        };
        assert_eq!(
            session.turns.last().unwrap().interruption,
            Some(crate::model::TurnInterruption::You)
        );
        assert!(backend.agent.user_stopped(session_id));
        assert!(Backend::reserve_runtime_start_if_absent(&backend, session_id).is_err());
        assert!(call(command()).is_ok(), "a repeated Stop is idempotent");
        let mut stored = backend.task_store.load().unwrap();
        let saved = stored.session_mut(session_id).unwrap();
        backend.task_store.hydrate(saved).unwrap();
        assert_eq!(
            saved.turns.last().unwrap().interruption,
            Some(crate::model::TurnInterruption::You)
        );
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn recovery_cancel_targets_only_the_observed_turn_and_runtime() {
    let root = std::env::temp_dir().join(format!("waku-recovery-cancel-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let (turn_id, history, revision) = {
        let mut state = backend.task_state.lock();
        let task = state.session_mut(session_id).unwrap();
        backend.task_store.hydrate(task).unwrap();
        task.begin_turn("in progress");
        task.status = crate::model::SessionStatus::Working;
        let identity = (
            task.turns.last().unwrap().id,
            task.history_generation,
            task.metadata_revision,
        );
        state.mark_session_dirty(session_id);
        backend.task_store.save(&mut state).unwrap();
        identity
    };
    let runtime = Uuid::new_v4();
    let capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        session_id,
        runtime_generation_entry(runtime, capture.clone(), &root),
    );
    let cancel = |target, turn, generation| {
        backend.handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id,
                runtime_id: target,
                command: Command::CancelRecoveryTurn {
                    turn_id: turn,
                    history_generation: generation,
                    metadata_revision: revision,
                },
            },
            EventSink::detached(),
            None,
        )
    };
    assert!(cancel(runtime, Uuid::new_v4(), history).is_err());
    assert!(cancel(runtime, turn_id, history + 1).is_err());
    assert!(cancel(Uuid::new_v4(), turn_id, history).is_err());
    assert_eq!(*capture.cancels.lock(), 0);
    assert!(!backend.agent.user_stopped(session_id));
    assert!(matches!(
        cancel(runtime, turn_id, history).unwrap(),
        ResponsePayload::Ack
    ));
    assert_eq!(*capture.cancels.lock(), 1);
    assert!(backend.agent.user_stopped(session_id));
    assert_eq!(
        backend.task_state.lock().sessions[0]
            .turns
            .last()
            .unwrap()
            .interruption,
        Some(crate::model::TurnInterruption::You)
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn stop_lost_turn_and_guarded_start_cannot_both_win() {
    let root = std::env::temp_dir().join(format!("waku-stop-start-race-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let (turn_id, history, revision) = {
        let mut state = backend.task_state.lock();
        let task = state.session_mut(session_id).unwrap();
        backend.task_store.hydrate(task).unwrap();
        task.begin_turn("in progress");
        task.status = crate::model::SessionStatus::Working;
        let identity = (
            task.turns.last().unwrap().id,
            task.history_generation,
            task.metadata_revision,
        );
        state.mark_session_dirty(session_id);
        backend.task_store.save(&mut state).unwrap();
        identity
    };
    let gate = std::sync::Barrier::new(3);
    let (results, received) = crossbeam_channel::bounded(2);
    let (release, released) = crossbeam_channel::bounded::<()>(1);
    std::thread::scope(|scope| {
        let results_start = results.clone();
        let backend_ref = &backend;
        let gate_ref = &gate;
        scope.spawn(move || {
            gate_ref.wait();
            let reservation = Backend::reserve_runtime_start_if_absent(backend_ref, session_id);
            results_start.send(("start", reservation.is_ok())).unwrap();
            if reservation.is_ok() {
                released.recv().unwrap();
            }
        });
        let backend_ref = &backend;
        let gate_ref = &gate;
        scope.spawn(move || {
            gate_ref.wait();
            let result = backend_ref.handle(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id,
                    runtime_id: Uuid::nil(),
                    command: Command::StopLostTurn {
                        turn_id,
                        history_generation: history,
                        metadata_revision: revision,
                    },
                },
                EventSink::detached(),
                None,
            );
            results.send(("stop", result.is_ok())).unwrap();
        });
        gate.wait();
        let first = received
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        let second = received
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        assert_ne!(
            first.1, second.1,
            "exactly one competing operation succeeds"
        );
        if first == ("start", true) || second == ("start", true) {
            release.send(()).unwrap();
        }
    });
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn recovery_cancel_attributes_a_previously_settled_turn_to_the_user() {
    let root =
        std::env::temp_dir().join(format!("waku-recovery-cancel-settled-{}", Uuid::new_v4()));
    let (backend, session_id) = surface_test_backend(&root);
    let (turn_id, history, revision) = {
        let mut state = backend.task_state.lock();
        let task = state.session_mut(session_id).unwrap();
        backend.task_store.hydrate(task).unwrap();
        task.begin_turn("in progress");
        task.interrupt_active_turn(crate::model::TurnInterruption::Daemon);
        task.status = crate::model::SessionStatus::Idle;
        let identity = (
            task.turns.last().unwrap().id,
            task.history_generation,
            task.metadata_revision,
        );
        state.mark_session_dirty(session_id);
        backend.task_store.save(&mut state).unwrap();
        identity
    };
    let runtime = Uuid::new_v4();
    let capture = Arc::new(CaptureDriver::default());
    backend.sessions.lock().insert(
        session_id,
        runtime_generation_entry(runtime, capture.clone(), &root),
    );
    let response = backend
        .handle(
            Request {
                request_id: Uuid::new_v4(),
                session_id,
                runtime_id: runtime,
                command: Command::CancelRecoveryTurn {
                    turn_id,
                    history_generation: history,
                    metadata_revision: revision,
                },
            },
            EventSink::detached(),
            None,
        )
        .unwrap();
    assert!(matches!(response, ResponsePayload::Ack));
    assert_eq!(*capture.cancels.lock(), 1);
    assert_eq!(
        backend.task_state.lock().sessions[0]
            .turns
            .last()
            .unwrap()
            .interruption,
        Some(crate::model::TurnInterruption::You)
    );
    let _ = std::fs::remove_dir_all(root);
}
