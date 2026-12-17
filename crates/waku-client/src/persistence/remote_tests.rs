use super::*;
use crate::{ClientMessage, PROTOCOL_VERSION, Request, ResponseOutcome, ServerMessage};
use crossbeam_channel::{Receiver, unbounded};
use std::time::Duration;

/// Real client transport; only the external daemon is replaced. Every command
/// is recorded so tests can prove which host received a destructive write.
struct DaemonFixture {
    supervisor: DaemonSupervisor,
    requests: Receiver<Request>,
    server: Option<std::thread::JoinHandle<()>>,
}

impl DaemonFixture {
    fn new() -> Self {
        Self::with_handler(|_| None)
    }

    fn with_handler(
        handler: impl Fn(&Command) -> Option<ResponsePayload> + Send + 'static,
    ) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (requests, received) = unbounded();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            drop(listener);
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            while let Ok(message) = socket.read() {
                let tungstenite::Message::Text(text) = message else {
                    continue;
                };
                let response = match serde_json::from_str::<ClientMessage>(&text).unwrap() {
                    ClientMessage::Hello { .. } => ServerMessage::Hello {
                        protocol_version: PROTOCOL_VERSION,
                        daemon_version: "test".into(),
                        daemon_commit: None,
                        agent_cli_available: false,
                        task_views_available: false,
                        transcript_windows_available: false,
                        landing_queue_available: false,
                        landing_receipts_available: false,
                    },
                    ClientMessage::Request(request) => {
                        let payload = match &request.command {
                            Command::GetSettings => ResponsePayload::Settings {
                                settings: DaemonSettings::default(),
                            },
                            _ => handler(&request.command).unwrap_or(ResponsePayload::Ack),
                        };
                        let request_id = request.request_id;
                        requests.send(request).unwrap();
                        if request_id.is_nil() {
                            continue;
                        }
                        ServerMessage::Response {
                            request_id,
                            outcome: ResponseOutcome::Ok { payload },
                        }
                    }
                    _ => break,
                };
                if socket
                    .send(tungstenite::Message::Text(
                        serde_json::to_string(&response).unwrap().into(),
                    ))
                    .is_err()
                {
                    break;
                }
            }
        });
        let supervisor = DaemonSupervisor::connect(&address, "test-token".into()).unwrap();
        assert!(matches!(
            received
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .command,
            Command::GetSettings
        ));
        Self {
            supervisor,
            requests: received,
            server: Some(server),
        }
    }

    fn next_request(&self) -> Request {
        self.requests.recv_timeout(Duration::from_secs(2)).unwrap()
    }
}

impl Drop for DaemonFixture {
    fn drop(&mut self) {
        self.supervisor.client().force_disconnect();
        self.server.take().unwrap().join().unwrap();
    }
}

struct StoreFixture {
    store: StateStore,
    root: PathBuf,
}

impl StoreFixture {
    fn new(local: &DaemonFixture) -> Self {
        let root = std::env::temp_dir().join(format!("remote-state-{}", Uuid::new_v4()));
        let mut store = StateStore::remote(local.supervisor.clone());
        store.app_state_path = root.join("app-state.json");
        store.app_settings_path = root.join("app-settings.json");
        store.legacy_settings_paths.clear();
        // Model an already loaded local catalog; remote catalogs are gated
        // separately and must never be assumed loaded merely by connecting.
        store.task_state_loaded.store(true, Ordering::Release);
        Self { store, root }
    }
}

impl Drop for StoreFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn desktop_preferences_and_state_remain_separate_files() {
    let local = DaemonFixture::with_handler(|command| match command {
        Command::LoadTaskState => Some(ResponsePayload::TaskState {
            projects: Vec::new(),
            sessions: Vec::new(),
            default_cwd: PathBuf::from("/fixture"),
            projectless_root: None,
        }),
        _ => None,
    });
    let fixture = StoreFixture::new(&local);
    assert!(!fixture.store.app_settings_path.exists());
    assert!(!fixture.store.app_state_path.exists());
    let mut state = fixture.store.load().unwrap();
    let initial_settings: serde_json::Value =
        serde_json::from_slice(&fs::read(&fixture.store.app_settings_path).unwrap()).unwrap();
    let initial_state: serde_json::Value =
        serde_json::from_slice(&fs::read(&fixture.store.app_state_path).unwrap()).unwrap();
    assert_eq!(initial_settings["analytics_enabled"], true);
    assert!(initial_settings.get("analytics_id").is_none());
    assert_eq!(
        initial_state["analytics_id"],
        state.analytics_id.to_string()
    );
    assert!(initial_state.get("analytics_enabled").is_none());
    assert!(state.sidebar_visible);
    assert!(!state.right_panel_visible);
    let mut old_state = initial_state.clone();
    old_state.as_object_mut().unwrap().remove("sidebar_visible");
    old_state
        .as_object_mut()
        .unwrap()
        .remove("right_panel_visible");
    let old_state: AppState = serde_json::from_value(old_state).unwrap();
    assert!(old_state.sidebar_visible);
    assert!(!old_state.right_panel_visible);

    state.analytics_enabled = false;
    let mut analytics_settings = serde_json::to_value(state.app_settings()).unwrap();
    let analytics_restored: AppSettings =
        serde_json::from_value(analytics_settings.clone()).unwrap();
    assert!(!analytics_restored.analytics_enabled);
    assert!(analytics_settings.get("analytics_id").is_none());
    let analytics_state: AppState =
        serde_json::from_value(serde_json::to_value(state.app_state()).unwrap()).unwrap();
    assert_eq!(analytics_state.analytics_id, state.analytics_id);
    analytics_settings
        .as_object_mut()
        .unwrap()
        .remove("analytics_enabled");
    let analytics_default: AppSettings = serde_json::from_value(analytics_settings).unwrap();
    assert!(analytics_default.analytics_enabled);

    state.theme.mode = waku_protocol::theme::ThemeMode::Light;
    state.language = AppLanguage::SimplifiedChinese;
    state.sidebar_width = 301.0;
    fixture.store.save_app_settings(&state).unwrap();
    fixture.store.save_app_state(&state).unwrap();

    let settings_text = fs::read_to_string(&fixture.store.app_settings_path).unwrap();
    assert!(settings_text.contains('\n'));
    let settings: serde_json::Value = serde_json::from_str(&settings_text).unwrap();
    assert_eq!(
        settings["theme"],
        serde_json::json!({"mode": "light", "light": "light", "dark": "dark"})
    );
    assert_eq!(settings["language"], "simplified-chinese");
    for key in [
        "computer_use_enabled",
        "computer_use_experiment_enabled",
        "computer_use_allowed_apps",
        "disabled_providers",
        "provider_binary_overrides",
        "version",
        "app_state_version",
        "selected_project",
        "selected_session",
        "last_provider",
        "last_model",
        "last_reasoning_effort",
        "last_service_tier",
        "last_context_window",
        "remembered_model_traits",
        "sidebar_visible",
        "right_panel_visible",
        "sidebar_width",
        "right_panel_width",
        "analytics_id",
    ] {
        assert!(
            settings.get(key).is_none(),
            "{key} leaked into app settings"
        );
    }
    let app_state: serde_json::Value =
        serde_json::from_slice(&fs::read(&fixture.store.app_state_path).unwrap()).unwrap();
    assert_eq!(app_state["sidebar_width"], 301.0);
    assert_eq!(app_state["app_state_version"], APP_STATE_VERSION);
    for key in [
        "analytics_enabled",
        "favorite_models",
        "theme",
        "language",
        "computer_use_enabled",
        "computer_use_experiment_enabled",
        "computer_use_allowed_apps",
        "disabled_providers",
        "provider_binary_overrides",
    ] {
        assert!(app_state.get(key).is_none(), "{key} leaked into app state");
    }

    fs::write(
        &fixture.store.app_settings_path,
        settings_text.replace("simplified-chinese", "english"),
    )
    .unwrap();
    let restored = fixture.store.load().unwrap();
    assert_eq!(restored.language, AppLanguage::English);
    assert_eq!(restored.sidebar_width, 301.0);

    fs::write(
        &fixture.store.app_state_path,
        r#"{"version":1,"sidebar_width":333.0,"right_panel_visible":true}"#,
    )
    .unwrap();
    let restored = fixture.store.load().unwrap();
    assert_eq!(restored.sidebar_width, DEFAULT_SIDEBAR_WIDTH);
    assert!(!restored.right_panel_visible);
    let rewritten: serde_json::Value =
        serde_json::from_slice(&fs::read(&fixture.store.app_state_path).unwrap()).unwrap();
    assert_eq!(rewritten["app_state_version"], APP_STATE_VERSION);
}

#[test]
fn offline_remote_submissions_survive_local_checkpoint_and_restart() {
    let local = DaemonFixture::with_handler(|command| match command {
        Command::LoadTaskState => Some(ResponsePayload::TaskState {
            projects: Vec::new(),
            sessions: Vec::new(),
            default_cwd: PathBuf::from("/fixture"),
            projectless_root: None,
        }),
        _ => None,
    });
    let fixture = StoreFixture::new(&local);
    let store = &fixture.store;
    let mut state = PersistedState::empty();
    let project = Uuid::new_v4();
    let mut session = AgentSession::new(project, ProviderKind::Codex);
    let make = |text: &str| SavedDraft {
        id: Uuid::new_v4(),
        target: ComposerDraftTarget::Session {
            session_id: session.id,
        },
        project_id: project,
        created_at: 10,
        hidden: false,
        draft: ComposerDraft {
            text: text.into(),
            ..Default::default()
        },
    };
    let mut first = make("first prompt\nwith pasted payload");
    first.draft.attachments.push(ComposerDraftAttachment {
        path: PathBuf::from("/remote/image.png"),
        mention: "image.png".into(),
        name: "image.png".into(),
        is_dir: false,
        is_image: true,
        blob_reference: Some("blob:fixture".into()),
        pasted_text_preview: None,
        session_id: None,
    });
    first.draft.annotations.push(ComposerDraftAnnotation {
        id: 3,
        message_id: Uuid::new_v4(),
        spans: Vec::new(),
        comment: "preserve this annotation".into(),
        file: None,
        history: None,
    });
    let second = make("second prompt");
    state.remote_submission_drafts = vec![first.clone(), second.clone()];
    session.begin_turn("first prompt");
    session.messages.last_mut().unwrap().id = first.id;
    state.selected_session = Some(session.id);
    state.sessions.push(session.clone());
    store.save_app_state(&state).unwrap();
    assert!(
        local.requests.is_empty(),
        "offline checkpoint must not contact a daemon"
    );
    let disk = read_app_state_file(&store.app_state_path).unwrap();
    assert_eq!(
        disk.remote_submission_drafts,
        [first.clone(), second.clone()]
    );

    // Opening a turn locally is not proof of delivery. Keep both backups.
    state.retire_started_remote_submission_drafts();
    assert_eq!(state.remote_submission_drafts.len(), 2);
    // Both queued entries for the same session recover independently.
    let restarted = store.load().unwrap();
    assert!(restarted.remote_submission_drafts.is_empty());
    assert_eq!(restarted.saved_drafts, [second.clone(), first.clone()]);
    assert_eq!(
        read_app_state_file(&store.app_state_path)
            .unwrap()
            .selected_session,
        Some(session.id)
    );
    let restarted_again = store.load().unwrap();
    assert_eq!(restarted_again.saved_drafts, restarted.saved_drafts);
    assert!(restarted_again.remote_submission_drafts.is_empty());

    // In a live app, only an actual matching provider start retires a backup.
    state.sessions[0].mark_active_turn_provider_started();
    state.retire_started_remote_submission_drafts();
    assert_eq!(state.remote_submission_drafts, [second]);
}

#[test]
fn offline_remote_checkpoint_rejects_write_failure_and_excludes_incognito() {
    let local = DaemonFixture::new();
    let mut fixture = StoreFixture::new(&local);
    let mut state = PersistedState::empty();
    let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
    session.incognito = true;
    state.remote_submission_drafts.push(SavedDraft {
        id: Uuid::new_v4(),
        target: ComposerDraftTarget::Session {
            session_id: session.id,
        },
        project_id: session.project_id,
        created_at: 10,
        hidden: false,
        draft: ComposerDraft {
            text: "private fixture text".into(),
            ..Default::default()
        },
    });
    state.sessions.push(session);
    fixture.store.save_app_state(&state).unwrap();
    let bytes = fs::read_to_string(&fixture.store.app_state_path).unwrap();
    assert!(!bytes.contains("private fixture text"));
    // An unwritable destination must report failure, never claim durability.
    fixture.store.app_state_path = fixture.root.join("blocked");
    fs::create_dir(&fixture.store.app_state_path).unwrap();
    state.selected_project = Some(Uuid::new_v4());
    assert!(fixture.store.save_app_state(&state).is_err());
    assert!(local.requests.is_empty());
}

#[test]
fn failed_remote_deletion_keeps_ownership_so_retry_cannot_reach_local() {
    let local = DaemonFixture::new();
    let fixture = StoreFixture::new(&local);
    let store = &fixture.store;
    let host = Uuid::new_v4();
    let session = Uuid::new_v4();
    let owner = DaemonKey::Remote(host);
    store.daemons.replace_remote_catalog(host, &[], &[session]);

    // Cached remote catalog, with no connection yet.
    assert!(
        store.remove_session(session).is_err(),
        "offline deletion reported success"
    );
    assert_eq!(store.daemons.session_owner(session), owner);

    let remote = DaemonFixture::new();
    store.daemons.add_remote(host, remote.supervisor.clone());
    remote.supervisor.client().force_disconnect();
    assert!(store.remove_session(session).is_err());
    assert_eq!(store.daemons.session_owner(session), owner);
    assert!(store.remove_session(session).is_err());
    assert_eq!(store.daemons.session_owner(session), owner);
    assert!(
        local.requests.is_empty(),
        "remote deletion leaked to local daemon"
    );
}

#[test]
fn managed_access_edits_save_before_first_turn_without_publishing_ordinary_drafts() {
    let local = DaemonFixture::new();
    let fixture = StoreFixture::new(&local);
    let mut state = PersistedState::empty();
    for managed in [true, false] {
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        session.boss_managed = managed;
        session.runtime_mode = RuntimeMode::FullAccess;
        state.push_session(session);
    }
    fixture.store.save(&mut state).unwrap();
    let Command::SaveTaskState { sessions, .. } = local.next_request().command else {
        panic!("expected save");
    };
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, state.sessions[0].id);
    assert_eq!(sessions[0].runtime_mode, RuntimeMode::FullAccess);
    assert_eq!(state.dirty_sessions, HashSet::from([state.sessions[1].id]));
}

#[test]
fn merged_saves_are_isolated_and_unloaded_remote_catalogs_are_never_written() {
    let local = DaemonFixture::new();
    let remote = DaemonFixture::new();
    let fixture = StoreFixture::new(&local);
    let store = &fixture.store;
    let host = Uuid::new_v4();
    let offline_host = Uuid::new_v4();
    store.daemons.add_remote(host, remote.supervisor.clone());
    let mut state = PersistedState::empty();
    for (index, owner) in [
        DaemonKey::Local,
        DaemonKey::Remote(host),
        DaemonKey::Remote(offline_host),
    ]
    .into_iter()
    .enumerate()
    {
        let project = Project::from_path(fixture.root.join(index.to_string()));
        let mut session = AgentSession::new(project.id, ProviderKind::Codex);
        session.begin_turn("A task belonging to one host");
        store.daemons.claim_project(project.id, owner);
        store.daemons.claim_session(session.id, owner);
        state.dirty_sessions.insert(session.id);
        state.projects.push(project);
        state.sessions.push(session);
    }

    store.save(&mut state).unwrap();
    assert!(
        remote.requests.is_empty(),
        "connecting is not permission to replace a remote catalog"
    );
    assert_eq!(
        state.dirty_sessions,
        HashSet::from([state.sessions[1].id, state.sessions[2].id])
    );
    let local_save = local.next_request();
    let remote_project = state.projects[1].id;
    let remote_session = state.sessions[1].id;
    store
        .daemons
        .replace_remote_catalog(host, &[remote_project], &[remote_session]);
    store.save(&mut state).unwrap();
    let remote_save = remote.next_request();
    for (request, index) in [(local_save, 0), (remote_save, 1)] {
        let Command::SaveTaskState {
            projects,
            live_session_ids,
            sessions,
            ..
        } = request.command
        else {
            panic!("expected save");
        };
        assert_eq!(
            projects
                .iter()
                .map(|project| project.id)
                .collect::<Vec<_>>(),
            [state.projects[index].id]
        );
        assert_eq!(live_session_ids, [state.sessions[index].id]);
        assert_eq!(
            sessions
                .iter()
                .map(|session| session.id)
                .collect::<Vec<_>>(),
            [state.sessions[index].id]
        );
    }
    assert_eq!(state.dirty_sessions, HashSet::from([state.sessions[2].id]));
}

fn transcript_match(relevance: u32) -> SessionMessageMatch {
    SessionMessageMatch {
        session_id: Uuid::new_v4(),
        message_id: Uuid::new_v4(),
        source: crate::model::MessageRole::Assistant,
        snippet: "needle".into(),
        relevance: Some(relevance),
        session_updated_at: Some(1),
    }
}

#[test]
fn transcript_search_publishes_fast_hosts_and_merges_before_limiting() {
    let weak = transcript_match(1);
    let strong = transcript_match(100);
    let strong_id = strong.session_id;
    let (release, gate) = unbounded();
    let local = DaemonFixture::with_handler(move |command| {
        if matches!(command, Command::SearchSessionMessages { .. }) {
            gate.recv_timeout(Duration::from_secs(10)).unwrap();
            Some(ResponsePayload::SessionMessageMatches {
                matches: vec![weak.clone()],
            })
        } else {
            None
        }
    });
    let remote = DaemonFixture::with_handler(move |command| {
        matches!(command, Command::SearchSessionMessages { .. }).then(|| {
            ResponsePayload::SessionMessageMatches {
                matches: vec![strong.clone()],
            }
        })
    });
    let fixture = StoreFixture::new(&local);
    fixture
        .store
        .daemons
        .add_remote(Uuid::new_v4(), remote.supervisor.clone());
    let (updates_tx, updates_rx) = unbounded();
    let search = fixture.store.session_message_search_with_updates(
        "needle".into(),
        1,
        SessionMessageSearchScope::Active,
        None,
        move |update| {
            updates_tx.send(update).unwrap();
        },
    );
    let worker = std::thread::spawn(search);
    let first = updates_rx.recv_timeout(Duration::from_secs(5));
    // Release before asserting, so a sequential-search regression cannot hang cleanup.
    release.send(()).unwrap();
    let final_hits = worker.join().unwrap().unwrap();
    let first = first.expect("the fast remote must publish while the local host is blocked");
    assert_eq!(first.pending, 1);
    assert_eq!(first.matches[0].session_id, strong_id);
    assert_eq!(final_hits.len(), 1);
    assert_eq!(final_hits[0].session_id, strong_id);
}

#[test]
fn transcript_search_prefers_sidebar_tasks_before_the_result_cap() {
    let sidebar_hit = transcript_match(1);
    let sidebar_id = sidebar_hit.session_id;
    let other_hit = transcript_match(100);
    let other_id = other_hit.session_id;
    let local = DaemonFixture::with_handler(move |command| {
        let Command::SearchSessionMessages {
            session_ids, limit, ..
        } = command
        else {
            return None;
        };
        let matches = [&other_hit, &sidebar_hit]
            .into_iter()
            .filter(|hit| {
                session_ids
                    .as_ref()
                    .is_none_or(|ids| ids.contains(&hit.session_id))
            })
            .take(*limit)
            .cloned()
            .collect();
        Some(ResponsePayload::SessionMessageMatches { matches })
    });
    let fixture = StoreFixture::new(&local);

    let hits = fixture.store.session_message_search_with_priority(
        "needle".into(),
        1,
        SessionMessageSearchScope::Active,
        Some(vec![other_id, sidebar_id]),
        HashSet::from([sidebar_id]),
        |_| {},
    )()
    .unwrap();

    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].session_id, sidebar_id);
}

#[test]
fn transcript_search_reports_partial_total_and_disconnected_host_failures() {
    // An unexpected payload is a failed search, never a successful empty result.
    let failing = DaemonFixture::new();
    let hit = transcript_match(100);
    let good = DaemonFixture::with_handler(move |command| {
        matches!(command, Command::SearchSessionMessages { .. }).then(|| {
            ResponsePayload::SessionMessageMatches {
                matches: vec![hit.clone()],
            }
        })
    });
    let fixture = StoreFixture::new(&failing);
    let host = Uuid::new_v4();
    fixture
        .store
        .daemons
        .add_remote(host, good.supervisor.clone());
    let (tx, rx) = unbounded();
    let hits = fixture.store.session_message_search_with_updates(
        "needle".into(),
        10,
        SessionMessageSearchScope::Active,
        None,
        move |update| {
            tx.send(update).unwrap();
        },
    )()
    .unwrap();
    assert_eq!(hits.len(), 1);
    let settled = rx.iter().last().unwrap();
    assert_eq!((settled.pending, settled.failed, settled.total), (0, 1, 2));
    fixture.store.daemons.detach_remote(host);
    let (tx, rx) = unbounded();
    assert!(
        fixture.store.session_message_search_with_updates(
            "needle".into(),
            10,
            SessionMessageSearchScope::Active,
            None,
            move |update| {
                tx.send(update).unwrap();
            },
        )()
        .is_err()
    );
    let settled = rx.iter().last().unwrap();
    assert_eq!((settled.pending, settled.failed, settled.total), (0, 1, 1));
    let remote_task = Uuid::new_v4();
    fixture
        .store
        .daemons
        .claim_session(remote_task, DaemonKey::Remote(host));
    let (tx, rx) = unbounded();
    assert!(
        fixture.store.session_message_search_with_updates(
            "needle".into(),
            10,
            SessionMessageSearchScope::Active,
            Some(vec![remote_task]),
            move |update| {
                tx.send(update).unwrap();
            },
        )()
        .is_err()
    );
    let settled = rx.iter().last().unwrap();
    assert_eq!((settled.pending, settled.failed, settled.total), (0, 1, 1));
}

#[test]
fn legacy_desktop_selection_backfills_from_selected_session() {
    let project = Project::from_path(PathBuf::from("/fixture"));
    let mut session = AgentSession::new(project.id, ProviderKind::Codex);
    session.begin_turn("Started");
    session.finish_active_turn(waku_protocol::model::TurnStatus::Completed);
    session.model = Some("gpt-5.6-luna".into());
    session.reasoning_effort = Some("xhigh".into());
    session.service_tier = Some("fast".into());
    let selected = session.id;
    let stored_project = project.clone();
    let stored_session = session.clone();
    let local = DaemonFixture::with_handler(move |command| match command {
        Command::LoadTaskState => Some(ResponsePayload::TaskState {
            projects: vec![stored_project.clone()],
            sessions: vec![stored_session.list_projection()],
            default_cwd: PathBuf::from("/fixture"),
            projectless_root: None,
        }),
        Command::HydrateSession { session_id } if *session_id == selected => {
            Some(ResponsePayload::Session {
                session: Some(stored_session.clone()),
            })
        }
        _ => None,
    });
    let fixture = StoreFixture::new(&local);
    let mut original = PersistedState::empty();
    original.selected_project = Some(project.id);
    original.selected_session = Some(selected);
    original.projects.push(project);
    original.sessions.push(session);
    let mut old_state = serde_json::to_value(original.app_state()).unwrap();
    for key in ["last_model", "last_reasoning_effort", "last_service_tier"] {
        old_state.as_object_mut().unwrap().remove(key);
    }
    fs::create_dir_all(&fixture.root).unwrap();
    fs::write(
        &fixture.store.app_state_path,
        serde_json::to_vec(&old_state).unwrap(),
    )
    .unwrap();

    let mut restored = fixture.store.load().unwrap();
    fixture.store.hydrate(&mut restored.sessions[0]).unwrap();
    restored.backfill_remembered_selection();
    assert_eq!(restored.last_model.as_deref(), Some("gpt-5.6-luna"));
    assert_eq!(restored.last_reasoning_effort.as_deref(), Some("xhigh"));
    assert_eq!(restored.last_service_tier.as_deref(), Some("fast"));
}
