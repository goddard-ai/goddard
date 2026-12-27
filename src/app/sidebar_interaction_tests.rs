//! Real-window acceptance for the sidebar's group-local Option engagement.
//!
//! Unlike the row-mapping unit tests in `sidebar.rs`, these tests paint a
//! full `Waku` view in GPUI's test platform — against a scripted daemon on
//! a loopback socket — and drive it with simulated pointer, modifier, and
//! keystroke input. Assertions read the engagement cell plus painted
//! element bounds, so coverage is the real input → render → hit-test path,
//! not source inspection.

use super::sidebar::{SessionDateGroup, SidebarGroupAlt};
use super::*;

use std::collections::HashMap;
use std::net::TcpListener;
use std::sync::Mutex;
use std::time::Duration;

use waku_client::{DaemonKey, DaemonSettings, PROTOCOL_VERSION};
use waku_protocol::boss::{
    BossIdentity, BossResourcePolicy, BossState, EmployeeLifecycle,
};
use waku_protocol::{
    ClientMessage, Command, ResponseOutcome, ResponsePayload, ServerMessage,
};

/// Serializes the fixture: `GODDARD_DATA_DIR` is process-global, so tests
/// that install an isolated data dir must not interleave with each other
/// (or with a sibling that would read the user's real dev state).
static WAKU_FIXTURE_ENV: Mutex<()> = Mutex::new(());

/// A scripted stand-in daemon. Accepts every connection the client opens —
/// the supervisor, its health probes, and any independent channels — and
/// answers the handshake plus the requests `Waku::new` and its first frames
/// issue. Requests outside the scripted set get a generic `Ack`; the
/// nil request id is the client's fire-and-forget convention and earns no
/// reply, matching the real daemon.
#[allow(dead_code)]
struct FixtureDaemon {
    address: String,
    sessions: Arc<Mutex<HashMap<Uuid, AgentSession>>>,
}

impl FixtureDaemon {
    fn start(task_state: (Vec<Project>, Vec<AgentSession>, PathBuf)) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let sessions = Arc::new(Mutex::new(
            task_state
                .1
                .iter()
                .map(|session| (session.id, session.clone()))
                .collect(),
        ));
        let fixture = Self {
            address,
            sessions: sessions.clone(),
        };
        let (projects, task_sessions, default_cwd) = task_state;
        std::thread::Builder::new()
            .name("waku-fixture-daemon".into())
            .spawn(move || {
                while let Ok((stream, _)) = listener.accept() {
                    stream.set_read_timeout(Some(Duration::from_secs(60))).ok();
                    let projects = projects.clone();
                    let task_sessions = task_sessions.clone();
                    let default_cwd = default_cwd.clone();
                    let sessions = sessions.clone();
                    std::thread::Builder::new()
                        .name("waku-fixture-daemon-conn".into())
                        .spawn(move || {
                            fixture_daemon_connection(
                                stream,
                                projects,
                                task_sessions,
                                default_cwd,
                                sessions,
                            );
                        })
                        .ok();
                }
            })
            .unwrap();
        fixture
    }

    fn connect(&self) -> waku_client::DaemonSupervisor {
        waku_client::DaemonSupervisor::connect(&self.address, "fixture-token".into()).unwrap()
    }
}

fn fixture_daemon_connection(
    stream: std::net::TcpStream,
    projects: Vec<Project>,
    task_sessions: Vec<AgentSession>,
    default_cwd: PathBuf,
    sessions: Arc<Mutex<HashMap<Uuid, AgentSession>>>,
) {
    let Ok(mut socket) = tungstenite::accept(stream) else {
        return;
    };
    loop {
        let message = match socket.read() {
            Ok(tungstenite::Message::Text(text)) => text,
            Ok(tungstenite::Message::Close(_)) | Err(_) => return,
            Ok(_) => continue,
        };
        let Ok(message) = serde_json::from_str::<ClientMessage>(message.as_ref()) else {
            return;
        };
        match message {
            ClientMessage::Hello { .. } => {
                let reply = ServerMessage::Hello {
                    protocol_version: PROTOCOL_VERSION,
                    daemon_version: "fixture".into(),
                    daemon_commit: None,
                    agent_cli_available: false,
                    task_views_available: false,
                    transcript_windows_available: false,
                    landing_queue_available: false,
                    landing_receipts_available: false,
                };
                if socket
                    .send(tungstenite::Message::Text(
                        serde_json::to_string(&reply).unwrap().into(),
                    ))
                    .is_err()
                {
                    return;
                }
            }
            ClientMessage::Request(request) if request.request_id.is_nil() => {
                // Fire-and-forget control message — no response.
            }
            ClientMessage::Request(request) => {
                let payload = match request.command {
                    Command::GetSettings => ResponsePayload::Settings {
                        settings: DaemonSettings {
                            boss_experiment_enabled: true,
                            // A probe thread cannot wake the test scheduler.
                            computer_use_experiment_enabled: false,
                            ..DaemonSettings::default()
                        },
                    },
                    Command::LoadTaskState => ResponsePayload::TaskState {
                        projects: projects.clone(),
                        sessions: task_sessions.clone(),
                        default_cwd: default_cwd.clone(),
                        projectless_root: None,
                    },
                    Command::UpdateSettings { .. } => ResponsePayload::Ack,
                    Command::ProbeComputerPermissions { .. } => {
                        ResponsePayload::ComputerPermissions {
                            permissions: waku_protocol::computer_use::ComputerPermissions {
                                screen_recording: false,
                                accessibility: false,
                            },
                        }
                    }
                    Command::HydrateSession { session_id } => ResponsePayload::Session {
                        session: sessions.lock().unwrap().get(&session_id).cloned(),
                    },
                    Command::LoadComposerDrafts => ResponsePayload::ComposerDrafts {
                        drafts: Default::default(),
                    },
                    Command::SaveTaskState { .. } => ResponsePayload::TaskStateSaved {
                        sessions: Vec::new(),
                    },
                    Command::RemoveSession { .. } | Command::SweepBlobs => ResponsePayload::Ack,
                    _ => ResponsePayload::Ack,
                };
                let reply = ServerMessage::Response {
                    request_id: request.request_id,
                    outcome: ResponseOutcome::Ok { payload },
                };
                if socket
                    .send(tungstenite::Message::Text(
                        serde_json::to_string(&reply).unwrap().into(),
                    ))
                    .is_err()
                {
                    return;
                }
            }
            ClientMessage::Shutdown => return,
            _ => {}
        }
    }
}

/// Installs the app-level services `Waku::new` and its render path expect:
/// fonts, localization-free translations, theme, input/keymap, menus, and
/// the host platform hooks `waku-ui` panics without. Mirrors `lib.rs`'s
/// `app.run` preamble minus the pieces that touch the real OS or the
/// user's own state.
fn install_test_app(cx: &mut App) {
    crate::assets::register_fonts(cx).expect("register bundled fonts");
    crate::fonts::prefetch(cx);
    crate::input::init(cx);
    crate::ui::menu::init(cx);
    crate::app::init_composer_autocomplete(cx);
    crate::app::init_sidebar_keys(cx);
    crate::app::init_command_palette(cx);
    crate::app::weekly::init(cx);
    // The real platform hooks call `HasWindowHandle::window_handle`, which
    // test windows `unimplemented!` rather than fail — theme application
    // reaches them on every frame. No-ops keep the contract installed.
    waku_ui::host::install_host_platform(waku_ui::host::HostPlatform {
        increase_contrast: || false,
        reduce_transparency: || false,
        set_window_appearance: |_, _| {},
        configure_sidebar_material: |_, _, _, _| {},
    });
    crate::theme::init(cx);
    crate::platform::init_reduce_motion(cx);
    crate::bind_keys(cx);
}

/// A finished, started session row: one user turn, one assistant reply, a
/// reply timestamp that drives both the relative age and — under Option —
/// the calendar date label.
fn fixture_session(project_id: Uuid, title: &str, last_reply_at: u64) -> AgentSession {
    let mut session = AgentSession::new(project_id, ProviderKind::Codex);
    session.title = title.into();
    session.begin_turn("prompt");
    session.push_message(MessageRole::Assistant, "answer");
    if let Some(turn) = session.turns.last_mut() {
        turn.status = TurnStatus::Completed;
        turn.completed_at = Some(last_reply_at);
    }
    session.last_reply_at = Some(last_reply_at);
    session
}

fn boss_state_fixture(identity_seed: u8, employees: Vec<waku_protocol::boss::BossEmployee>) -> BossState {
    BossState {
        chat_prompts: Vec::new(),
        chat_timeline: Default::default(),
        chat_submissions: Vec::new(),
        chat_requests: Vec::new(),
        chat_events: Vec::new(),
        chat_appearances: Vec::new(),
        chat_read_position: None,
        counsel: Default::default(),
        employee_prompt_controls: Default::default(),
        identity: BossIdentity {
            id: Uuid::from_u128(0xB0550000_0000_4000_8000_000000000000 | identity_seed as u128),
            name: format!("Boss {identity_seed}"),
            avatar_seed: String::new(),
            avatar_style: Default::default(),
        },
        persona_id: Uuid::from_u128(0xB055A000_0000_4000_8000_000000000000 | identity_seed as u128),
        employee_persona_id: None,
        specialist_persona_ids: Default::default(),
        persona_defaults: Default::default(),
        persona_default_notice: None,
        session_id: None,
        personas: Vec::new(),
        employees,
        retired_employees: Default::default(),
        deliverables: Vec::new(),
        goals_viewed_at: None,
        planning: Vec::new(),
        outcomes: Vec::new(),
        instruction_pins: Vec::new(),
        completion_reports: Vec::new(),
        resource_policy: BossResourcePolicy::default(),
        next_sequence: 0,
        next_event_id: 0,
        name_cursor: 0,
        outbox: Vec::new(),
        waves: Vec::new(),
        wave_outbox: Vec::new(),
        chains: Vec::new(),
        revision: 0,
    }
}

fn boss_employee_fixture(
    session_id: Uuid,
    name: &str,
    purpose: Option<waku_protocol::boss::EmployeePurpose>,
    job_title: &str,
) -> waku_protocol::boss::BossEmployee {
    waku_protocol::boss::BossEmployee {
        number: None,
        controller_id: None,
        purpose,
        assignment_kind: Default::default(),
        plan_binding: None,
        plan_readiness: None,
        plan_blockers: Vec::new(),
        session_id,
        supervisor_id: Uuid::new_v4(),
        identity: BossIdentity {
            id: session_id,
            name: name.into(),
            avatar_seed: String::new(),
            avatar_style: Default::default(),
        },
        job_title: job_title.into(),
        persona_id: Uuid::new_v4(),
        work_goal: waku_protocol::boss::EmployeeGoal::Errand,
        created_at: Some(unix_time()),
        icon: None,
        permissions: Default::default(),
        boss_authority: false,
        pinned_files: Vec::new(),
        workspace_transition: false,
        expired_at: None,
        needs_attention: false,
        attention_viewed_at: None,
        blocker: None,
        blocker_event_id: None,
        cancelled: false,
        expiry: None,
        state: EmployeeLifecycle::Working.into(),
        ticket: None,
        queued_at: None,
        request_id: None,
        request_fingerprint: None,
        plan_id: None,
        item_id: None,
        assignment: None,
    }
}

/// The fixture app: a real `Waku` in a test window, its daemon state carved
/// to an isolated data dir, plus the two-boss sidebar arrangement the
/// group-local Option acceptance needs — repeated employee-section headers
/// on `Local` and a remote key, and two date-grouped task rows.
#[allow(dead_code)]
struct WakuFixture {
    view: Entity<Waku>,
    daemon: FixtureDaemon,
    sessions: FixtureSessions,
    _data_dir: PathBuf,
}

#[allow(dead_code)]
struct FixtureSessions {
    project: Project,
    today: AgentSession,
    yesterday: AgentSession,
    boss1_employee: AgentSession,
    boss2_employee: AgentSession,
    remote_key: DaemonKey,
}

fn unix_days_ago(days: u64) -> u64 {
    unix_time().saturating_sub(days * 86_400)
}

/// Build the app under an isolated `GODDARD_DATA_DIR`. The serving
/// worktree's data dir is on this process's environment (the dev watcher
/// exports it); the fixture must never read or write it, so the variable is
/// pointed at a per-test temp dir for construction and then restored.
fn open_waku_fixture(cx: &mut gpui::TestAppContext) -> (WakuFixture, &mut gpui::VisualTestContext) {
    let env_guard = WAKU_FIXTURE_ENV.lock().unwrap();
    let data_dir = std::env::temp_dir().join(format!("waku-sidebar-fixture-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&data_dir).unwrap();
    let previous_data_dir = std::env::var_os("GODDARD_DATA_DIR");
    // SAFETY: the fixture mutex above serializes every test that touches
    // this variable; construction is the only window in which the override
    // is visible.
    unsafe {
        std::env::set_var("GODDARD_DATA_DIR", &data_dir);
    }

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut project = Project::from_path(data_dir.join("fixture-project"));
        project.name = "Fixture Project".into();

        let today = fixture_session(project.id, "today task", unix_time() - 120);
        let yesterday = fixture_session(project.id, "yesterday task", unix_days_ago(1));
        let boss1_employee = fixture_session(project.id, "boss one employee", unix_time() - 60);
        let boss2_employee = fixture_session(project.id, "boss two employee", unix_time() - 30);
        // Boss-managed shells never render as ordinary task rows; the roster
        // sections own them.
        let mut boss1_employee_managed = boss1_employee.clone();
        boss1_employee_managed.boss_managed = true;
        let mut boss2_employee_managed = boss2_employee.clone();
        boss2_employee_managed.boss_managed = true;

        let remote_key = DaemonKey::Remote(Uuid::from_u128(0xBEEF_u128));

        let sessions = vec![
            today.clone(),
            yesterday.clone(),
            boss1_employee_managed.clone(),
            boss2_employee_managed.clone(),
        ];
        let daemon = FixtureDaemon::start((vec![project.clone()], sessions, data_dir.clone()));
        let supervisor = daemon.connect();

        cx.update(|cx| install_test_app(cx));
        // `Waku::new` builds its own entity, so `add_window_view`'s
        // `Context<V>` closure does not fit — open the window through `App`
        // the way `lib.rs` does and bind a `VisualTestContext` to it.
        let window = cx.update(|cx| {
            cx.open_window(
                gpui::WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::maximized(None, cx))),
                    ..Default::default()
                },
                |window, cx| Waku::new(window, cx, supervisor),
            )
        });
        cx.run_until_parked();
        let window = futures::FutureExt::now_or_never(window)
            .expect("window opening stalled")
            .unwrap();
        let view = window.root(cx).unwrap();
        use std::ops::Deref as _;
        let cx = gpui::VisualTestContext::from_window(*window.deref(), cx).into_mut();
        cx.run_until_parked();
        // Boss snapshots reach `boss_ui` through the event channel, which
        // the headless pump no longer wakes — drain until the map settles
        // (each drain can arm a refresh that feeds the next one).
        for _ in 0..4 {
            view.update(cx, |this, cx| this.drain_boss_events(cx));
            cx.run_until_parked();
        }

        (
            view,
            cx,
            project,
            today,
            yesterday,
            boss1_employee_managed,
            boss2_employee_managed,
            remote_key,
            daemon,
        )
    }));

    match previous_data_dir {
        Some(previous) => unsafe {
            std::env::set_var("GODDARD_DATA_DIR", previous);
        },
        None => unsafe {
            std::env::remove_var("GODDARD_DATA_DIR");
        },
    }
    drop(env_guard);

    let (view, cx, project, today, yesterday, boss1_employee, boss2_employee, remote_key, daemon) =
        match result {
            Ok(parts) => parts,
            Err(payload) => std::panic::resume_unwind(payload),
        };

    // Boss states arrive through the same channel the daemon's pushes use:
    // `boss_tx` → `drain_boss_events`, which rebuilds the roster maps the
    // sidebar groups from. Two bosses → two occurrences of each employee
    // section header.
    view.update(cx, |this, cx| {
        let DaemonKey::Remote(host) = remote_key else {
            unreachable!();
        };
        this.state
            .remote_hosts
            .push(waku_client::persistence::RemoteHost {
                id: host,
                name: "Fixture SSH host".into(),
                address: String::new(),
                token: String::new(),
                ssh_destination: Some("fixture-ssh".into()),
            });
        this.boss_tx
            .send((
                DaemonKey::Local,
                boss_state_fixture(
                    1,
                    vec![boss_employee_fixture(
                        boss1_employee.id,
                        "One",
                        Some(waku_protocol::boss::EmployeePurpose::Building),
                        "builder one",
                    )],
                ),
            ))
            .unwrap();
        this.boss_tx
            .send((
                remote_key,
                boss_state_fixture(
                    2,
                    vec![boss_employee_fixture(
                        boss2_employee.id,
                        "Two",
                        Some(waku_protocol::boss::EmployeePurpose::Building),
                        "builder two",
                    )],
                ),
            ))
            .unwrap();
        this.drain_boss_events(cx);
        // Expanded groups hold member rows until each avatar raster lands
        // or its real-clock wait lapses. The raster pipeline rides the
        // (test-silent) pump, so the fixture marks the roster released —
        // the production gate itself is covered by pure tests upstream.
        this.sidebar_employee_avatar_released
            .borrow_mut()
            .extend([boss1_employee.id, boss2_employee.id]);
        this.sidebar_rows_fingerprint.set(None);
        cx.notify();
    });
    cx.run_until_parked();

    (
        WakuFixture {
            view,
            daemon,
            sessions: FixtureSessions {
                project,
                today,
                yesterday,
                boss1_employee,
                boss2_employee,
                remote_key,
            },
            _data_dir: data_dir,
        },
        cx,
    )
}

/// The rows snapshot is `Rc`-shared: borrow the painted list to find header
/// positions rather than recomputing them.
fn view_read<'a>(app: &'a App, view: &'a Entity<Waku>) -> &'a Waku {
    view.read(app)
}

fn painted_rows(view: &Entity<Waku>, cx: &mut gpui::VisualTestContext) -> Vec<SidebarRow> {
    cx.read(|app| view.read(app).sidebar_rows_snapshot.borrow().clone().to_vec())
}

#[gpui::test]
fn removing_remote_host_clears_boss_and_counsel_rows(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = open_waku_fixture(cx);
    let key = fixture.sessions.remote_key;
    let DaemonKey::Remote(host) = key else {
        unreachable!();
    };
    fixture.view.update(cx, |this, cx| {
        this.remote_daemon_settings.insert(
            host,
            waku_client::DaemonSettings {
                boss_experiment_enabled: true,
                counsel_experiment_enabled: true,
                ..Default::default()
            },
        );
        cx.notify();
    });
    cx.run_until_parked();

    let rows = painted_rows(&fixture.view, cx);
    assert!(rows.contains(&SidebarRow::Boss(key)));
    assert!(rows.contains(&SidebarRow::Counsel(key)));

    let edit = bounds_of(cx, format!("boss-edit-remote-host-{host}"));
    cx.simulate_click(edit.center(), Modifiers::none());
    cx.run_until_parked();
    cx.read(|app| {
        let this = fixture.view.read(app);
        assert_eq!(this.settings_page, Some(SettingsPage::Daemon));
        assert!(this.remote_host_editor.is_some());
    });

    fixture.view.update(cx, |this, cx| {
        this.remove_remote_host(host, cx);
        let rows = this.sidebar_rows_cached();
        assert!(rows.contains(&SidebarRow::Boss(DaemonKey::Local)));
        assert!(!rows.contains(&SidebarRow::Boss(key)));
        assert!(!rows.contains(&SidebarRow::Counsel(key)));

        // A snapshot requested before removal can reach the UI afterward.
        this.boss_tx
            .send((key, boss_state_fixture(3, Vec::new())))
            .unwrap();
        this.drain_boss_events(cx);
        let rows = this.sidebar_rows_cached();
        assert!(!rows.contains(&SidebarRow::Boss(key)));
        assert!(!rows.contains(&SidebarRow::Counsel(key)));
    });
}

#[gpui::test]
fn sidebar_fixture_paints_repeated_group_headers(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = open_waku_fixture(cx);
    let rows = painted_rows(&fixture.view, cx);
    let headers: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| matches!(row, SidebarRow::Header(_)))
        .map(|(index, row)| (index, *row))
        .collect();
    assert!(!headers.is_empty(), "sidebar painted no headers: {rows:?}");
    let outcomes: Vec<_> = headers
        .iter()
        .filter(|(_, row)| matches!(row, SidebarRow::Header(SidebarGroup::Outcomes)))
        .collect();
    cx.read(|app| {
        let waku = view_read(app, &fixture.view);
        eprintln!(
            "boss_ui states={:?} hosts={:?} active={:?} managed={:?} purposes={:?} employees={:?}",
            waku.boss_ui.states.keys().collect::<Vec<_>>(),
            waku.boss_ui.hosts,
            waku.boss_ui.active,
            waku.boss_ui.managed,
            waku.boss_ui.employee_purposes,
            waku.boss_ui.states.values().map(|s| s.employees.len()).collect::<Vec<_>>(),
        );
    });
    eprintln!("painted rows: {rows:?}");
    assert_eq!(
        outcomes.len(),
        2,
        "expected two Outcomes headers, one per boss: {headers:?}"
    );
}

fn leaked(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

fn header_row_indexes(rows: &[SidebarRow], group: SidebarGroup) -> Vec<usize> {
    rows.iter()
        .enumerate()
        .filter(|(_, row)| matches!(row, SidebarRow::Header(g) if *g == group))
        .map(|(index, _)| index)
        .collect()
}

fn bounds_of(cx: &mut gpui::VisualTestContext, selector: String) -> gpui::Bounds<gpui::Pixels> {
    cx.debug_bounds(leaked(selector.clone()))
        .unwrap_or_else(|| panic!("{selector} did not paint"))
}

#[gpui::test]
fn clicking_a_task_terminal_opens_its_task_and_focuses_its_panel(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = open_waku_fixture(cx);
    let owner = fixture.sessions.today.id;
    let other = fixture.sessions.yesterday.id;
    let terminal_id = fixture.view.update(cx, |this, cx| {
        this.request_session_activation(owner, SessionActivationTransition::Visit, cx);
        this.set_right_panel_visible(false, cx);
        let terminal_id = this
            .create_terminal(fixture._data_dir.clone(), Some(owner), None, cx)
            .unwrap();
        this.request_session_activation(other, SessionActivationTransition::Visit, cx);
        this.set_sidebar_group_collapsed(SidebarGroup::Terminals, false, cx);
        this.reveal_sidebar_terminal(terminal_id);
        terminal_id
    });
    cx.run_until_parked();

    let row = bounds_of(cx, format!("sidebar-terminal-{terminal_id}"));
    cx.simulate_click(row.center(), Modifiers::none());
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        let app = fixture.view.read(cx);
        assert_eq!(app.state.selected_session, Some(owner));
        assert!(app.right_panel_visible);
        assert_eq!(
            app.focused_right_panel_terminal(window, cx),
            Some(terminal_id)
        );
    });
}

#[gpui::test]
fn a_terminal_requested_by_a_background_task_opens_in_its_panel(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = open_waku_fixture(cx);
    let workspace = &fixture.sessions.project.path;
    std::fs::create_dir(workspace).unwrap();
    let owner = fixture.sessions.today.id;
    let other = fixture.sessions.yesterday.id;

    fixture.view.update(cx, |app, cx| {
        app.request_session_activation(other, SessionActivationTransition::Visit, cx);
        app.set_right_panel_visible(false, cx);
        app.task_terminal_tx.send((DaemonKey::Local, owner)).unwrap();
        assert!(app.drain_task_terminal_events(cx));
        assert_eq!(app.state.selected_session, Some(other));
        assert!(!app.right_panel_visible);

        app.request_session_activation(owner, SessionActivationTransition::Visit, cx);
        assert!(app.right_panel_visible);
        let terminal_id = app
            .active_right_panel_surface()
            .and_then(RightPanelSurface::terminal_id)
            .unwrap();
        let record = &app.terminal_records[&terminal_id];
        assert_eq!(record.session, Some(owner));
        assert_eq!(
            app.terminal_spawn_directory(record).as_deref(),
            Some(workspace.as_path())
        );
    });
}

#[gpui::test]
fn command_j_reopens_the_terminal_when_its_workspace_returns(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = open_waku_fixture(cx);
    let workspace = &fixture.sessions.project.path;
    let parked_workspace = fixture._data_dir.join("parked-workspace");
    std::fs::create_dir(workspace).unwrap();
    fixture.view.update(cx, |this, cx| {
        this.request_session_activation(
            fixture.sessions.today.id,
            SessionActivationTransition::Visit,
            cx,
        );
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let app = fixture.view.read(cx);
        assert_eq!(app.state.selected_session, Some(fixture.sessions.today.id));
        window.focus(&app.composer_focus(cx), cx);
    });
    cx.simulate_keystrokes("secondary-j");
    let terminal_id = fixture.view.read_with(cx, |app, _| {
        let terminal_id = app
            .active_right_panel_surface()
            .and_then(RightPanelSurface::terminal_id)
            .expect("Command-J should open the terminal tab");
        assert!(app.right_panel_terminals.contains_key(&terminal_id));
        terminal_id
    });

    std::fs::rename(workspace, &parked_workspace).unwrap();
    cx.update(|window, cx| {
        fixture.view.update(cx, |app, cx| {
            app.ensure_right_panel_terminals(cx);
            assert!(!app.right_panel_terminals.contains_key(&terminal_id));
            window.focus(&app.composer_focus(cx), cx);
        });
    });
    std::fs::rename(&parked_workspace, workspace).unwrap();

    cx.simulate_keystrokes("secondary-j");
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        let app = fixture.view.read(cx);
        assert_eq!(
            app.focused_right_panel_terminal(window, cx),
            Some(terminal_id)
        );
        assert_eq!(
            app.right_panel_terminals[&terminal_id]
                .read(cx)
                .spawn_directory(),
            workspace
        );
    });
}

#[gpui::test]
fn sidebar_multi_selection_keeps_only_unfinished_tasks(cx: &mut gpui::TestAppContext) {
    use super::sidebar::SidebarSelection::Session;

    let (fixture, cx) = open_waku_fixture(cx);
    let first = fixture.sessions.today.id;
    let second = fixture.sessions.yesterday.id;
    cx.update(|window, cx| {
        fixture.view.update(cx, |this, cx| {
            let active = this.state.selected_session;
            this.sidebar_multi_selection.extend([Session(first), Session(second)]);
            this.sidebar_multi_selection_anchor = Some(Session(second));
            this.copy_working_directory_action(&CopyWorkingDirectory, window, cx);
            assert_eq!(this.sidebar_multi_selection.len(), 2);

            // A task that became ineligible while the menu was open stays selected.
            this.state.session_mut(second).unwrap().archived_at = Some(unix_time());
            assert_eq!(this.set_sessions_pinned(&[first, second], true, cx), 1);
            assert_eq!(this.sidebar_multi_selection, HashSet::from([Session(second)]));
            this.state.session_mut(second).unwrap().archived_at = None;
            this.mark_session_unread_action(&MarkSessionUnread, window, cx);
            assert!(this.sidebar_multi_selection.is_empty());
            assert_eq!(this.sidebar_multi_selection_anchor, None);
            assert_eq!(this.state.selected_session, active);
        });
    });
}

#[gpui::test]
fn sidebar_landed_group_sorts_by_landing_time(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = open_waku_fixture(cx);
    let first = fixture.sessions.today.id;
    let second = fixture.sessions.yesterday.id;
    fixture.view.update(cx, |this, cx| {
        this.state.boss_experiment_enabled = false;
        this.state.sidebar_ordering = SidebarOrdering::LastCreated;
        this.state.sessions.retain(|task| [first, second].contains(&task.id));
        for task in &mut this.state.sessions {
            task.status = SessionStatus::Idle;
            task.pinned_at = None;
            task.landed_at = None;
            task.updated_at = 1;
            let at = if task.id == first { 3_000 } else { 2_000 };
            task.work_activity = Some(
                serde_json::from_value(serde_json::json!({ "at": at, "landed": true })).unwrap(),
            );
        }

        this.state.sidebar_grouping = SidebarGrouping::Date;
        let project_id = fixture.sessions.project.id;
        let mut pinned = fixture_session(project_id, "Pinned task", unix_time());
        pinned.pinned_at = Some(unix_time());
        this.state.sessions.push(pinned);
        let regular = fixture_session(project_id, "Regular task", unix_time());
        let regular_id = regular.id;
        this.state.sessions.push(regular);

        let header = SidebarRow::Header(SidebarGroup::Landed);
        assert!(!this.sidebar_rows_cached().contains(&header));
        this.state.sidebar_show_landed = true;
        let assert_order = |this: &Waku, first, second| {
            let rows = this.sidebar_rows_cached();
            let index = rows.iter().position(|row| row == &header).unwrap();
            assert_eq!(
                rows[index + 1..index + 3],
                [SidebarRow::Session(first), SidebarRow::Session(second)]
            );
        };
        assert_order(this, first, second);
        let rows = this.sidebar_rows_cached();
        let pinned = rows
            .iter()
            .position(|row| *row == SidebarRow::Header(SidebarGroup::Pinned))
            .unwrap();
        let landed = rows.iter().position(|row| row == &header).unwrap();
        let regular = rows
            .iter()
            .position(|row| *row == SidebarRow::Session(regular_id))
            .unwrap();
        assert_eq!(landed, pinned + 3);
        assert!(landed < regular);


        let second_task = this.state.sessions.iter_mut().find(|task| task.id == second).unwrap();
        second_task.updated_at = 4;
        assert_order(this, first, second);

        let second_task = this.state.sessions.iter_mut().find(|task| task.id == second).unwrap();
        second_task.record_landing();
        assert_order(this, second, first);

        let second_task = this.state.sessions.iter_mut().find(|task| task.id == second).unwrap();
        second_task.record_steer_accepted();
        let rows = this.sidebar_rows_cached();
        let index = rows.iter().position(|row| row == &header).unwrap();
        assert_eq!(rows[index + 1], SidebarRow::Session(first));
        assert_ne!(rows[index + 2], SidebarRow::Session(second));

        let mut older = (0..5)
            .map(|offset| {
                let mut task = fixture_session(project_id, "Older landed task", 1);
                task.status = SessionStatus::Idle;
                task.updated_at = 1;
                task.work_activity = Some(
                    serde_json::from_value(serde_json::json!({
                        "at": 2_000 + offset, "landed": true
                    })).unwrap(),
                );
                task
            })
            .collect::<Vec<_>>();
        let oldest = older[0].id;
        this.state.sessions.append(&mut older);
        let fold = SidebarRow::ShowOlderTasks(SidebarGroup::Landed, 1);
        let rows = this.sidebar_rows_cached();
        assert!(rows.contains(&fold));
        assert!(!rows.contains(&SidebarRow::Session(oldest)));

        this.reveal_landed_or_dormant_sidebar_session(oldest, cx);
        let rows = this.sidebar_rows_cached();
        assert!(!rows.contains(&fold));
        assert!(rows.contains(&SidebarRow::Session(oldest)));

        this.state.boss_experiment_enabled = true;
        let employee = this.state.sessions.iter_mut().find(|task| task.id == first).unwrap();
        employee.boss_managed = true;
        this.set_sidebar_group_collapsed(SidebarGroup::Landed, true, cx);
        this.reveal_landed_or_dormant_sidebar_session(first, cx);
        assert!(this.sidebar_collapsed_groups.contains(&SidebarGroup::Landed));
        cx.notify();
    });
}

#[gpui::test]
fn sidebar_related_tasks_only_group_when_enabled(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = open_waku_fixture(cx);
    let child = fixture.sessions.today.id;
    let parent = fixture.sessions.yesterday.id;
    let parent_background = leaked(format!("sidebar-related-task-background-{parent}"));
    let child_background = leaked(format!("sidebar-related-task-background-{child}"));
    fixture.view.update(cx, |this, cx| {
        this.state.boss_experiment_enabled = false;
        this.state.sidebar_grouping = SidebarGrouping::Date;
        this.state.sidebar_ordering = SidebarOrdering::LastUpdated;
        this.state
            .sessions
            .retain(|task| [child, parent].contains(&task.id));
        let child = this
            .state
            .sessions
            .iter_mut()
            .find(|task| task.id == child)
            .unwrap();
        child.spawn_group_root = Some(parent);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds(child_background).is_none());
    assert!(cx.debug_bounds(parent_background).is_none());

    fixture.view.update(cx, |this, cx| {
        this.state.sidebar_group_related_tasks = true;
        cx.notify();
    });
    cx.run_until_parked();

    assert!(
        painted_rows(&fixture.view, cx)
            .windows(2)
            .any(|rows| { rows == [SidebarRow::Session(child), SidebarRow::Session(parent)] })
    );
    let top = cx.debug_bounds(child_background).unwrap();
    let bottom = cx.debug_bounds(parent_background).unwrap();
    let child_row = bounds_of(cx, format!("session-row-{child}"));
    let parent_row = bounds_of(cx, format!("session-row-{parent}"));
    assert_eq!(top.origin, child_row.origin);
    assert_eq!(top.size.width, child_row.size.width);
    assert_eq!(top.bottom(), bottom.top());
    assert_eq!(bottom, parent_row);

    fixture.view.update(cx, |this, cx| {
        this.state.sidebar_group_related_tasks = false;
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds(child_background).is_none());
    assert!(cx.debug_bounds(parent_background).is_none());
}

fn engaged_alt(view: &Entity<Waku>, cx: &mut gpui::VisualTestContext) -> Option<SidebarGroupAlt> {
    cx.read(|app| view.read(app).sidebar_group_alt.get())
}

fn header_center(
    cx: &mut gpui::VisualTestContext,
    group: SidebarGroup,
    occurrence: usize,
) -> gpui::Point<gpui::Pixels> {
    bounds_of(
        cx,
        format!(
            "sidebar-group-toggle-{}-{occurrence}",
            group.element_key()
        ),
    )
    .center()
}

fn eye_center(
    cx: &mut gpui::VisualTestContext,
    group: SidebarGroup,
    index: usize,
) -> gpui::Point<gpui::Pixels> {
    bounds_of(
        cx,
        format!("sidebar-group-alt-eye-{}-{index}", group.element_key()),
    )
    .center()
}

#[gpui::test]
fn employee_header_controls_align_with_boss_row(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = open_waku_fixture(cx);
    let group = SidebarGroup::Outcomes;
    let boss_sessions = [
        (DaemonKey::Local, fixture.sessions.today.id),
        (fixture.sessions.remote_key, fixture.sessions.yesterday.id),
    ];

    for collapsed in [false, true] {
        fixture.view.update(cx, |this, cx| {
            this.set_sidebar_group_collapsed(group, collapsed, cx);
            for (key, session_id) in boss_sessions {
                this.boss_ui.states.get_mut(&key).unwrap().session_id = Some(session_id);
                let session = this
                    .state
                    .sessions
                    .iter_mut()
                    .find(|session| session.id == session_id)
                    .unwrap();
                session.status = if collapsed {
                    SessionStatus::Working
                } else {
                    SessionStatus::Idle
                };
            }
            cx.notify();
        });
        cx.run_until_parked();

        let rows = painted_rows(&fixture.view, cx);
        let headers = header_row_indexes(&rows, group);
        assert_eq!(headers.len(), boss_sessions.len());
        for (occurrence, &index) in headers.iter().enumerate() {
            let key = rows[..index]
                .iter()
                .rev()
                .find_map(|row| match row {
                    SidebarRow::Boss(key) => Some(*key),
                    _ => None,
                })
                .expect("employee group must follow its Boss row");
            let center = header_center(cx, group, occurrence);
            move_pointer(cx, center);
            let eye = eye_center(cx, group, index);
            let brain = bounds_of(cx, format!("boss-brain-{key:?}")).center();
            assert_eq!(eye.x, brain.x);
            assert_eq!(eye.y, center.y);

            let header_status =
                format!("sidebar-group-status-{}-{occurrence}", group.element_key());
            let boss_status = format!("boss-sidebar-status-{key:?}");
            if collapsed {
                let status = bounds_of(cx, header_status).center();
                assert_eq!(status.x, bounds_of(cx, boss_status).center().x);
                assert_eq!(status.y, center.y);
            } else {
                assert!(cx.debug_bounds(leaked(header_status)).is_none());
                assert!(cx.debug_bounds(leaked(boss_status)).is_none());
            }
        }
    }
}

fn session_row_center(cx: &mut gpui::VisualTestContext, id: Uuid) -> gpui::Point<gpui::Pixels> {
    bounds_of(cx, format!("session-row-{id}")).center()
}

fn employee_row_center(cx: &mut gpui::VisualTestContext, id: Uuid) -> gpui::Point<gpui::Pixels> {
    bounds_of(cx, format!("employee-row-{id}")).center()
}

fn move_pointer(cx: &mut gpui::VisualTestContext, point: gpui::Point<gpui::Pixels>) {
    cx.simulate_mouse_move(point, None, Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn sidebar_peek_survives_option_release_until_pointer_exit(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = open_waku_fixture(cx);
    let row = leaked(format!("session-row-{}", fixture.sessions.today.id));
    cx.update(|_, cx| {
        cx.set_reduce_motion(true);
        fixture.view.update(cx, |this, cx| {
            this.sidebar_visible = false;
            cx.notify();
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds(row).is_none());
    move_pointer(cx, point(px(2.), px(200.)));
    move_pointer(cx, point(px(100.), px(200.)));
    assert!(cx.debug_bounds(row).is_some());

    cx.simulate_modifiers_change(Modifiers {
        alt: true,
        ..Modifiers::none()
    });
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.simulate_modifiers_change(Modifiers::none());
    // GPUI synthesizes this keystroke on lone modifier release only in
    // active windows. The test platform's window is inactive.
    cx.simulate_keystrokes("alt");
    assert!(
        cx.debug_bounds(row).is_some(),
        "Option release hid the peek"
    );

    move_pointer(cx, point(px(800.), px(200.)));
    assert!(cx.debug_bounds(row).is_none(), "pointer exit kept the peek");
}

#[gpui::test]
fn sidebar_peek_keeps_terminal_menu_actions_and_inline_rename_visible(
    cx: &mut gpui::TestAppContext,
) {
    let (fixture, cx) = open_waku_fixture(cx);
    let terminal = fixture.view.update(cx, |this, cx| {
        cx.set_reduce_motion(true);
        this.sidebar_visible = false;
        let id = this
            .create_terminal(fixture._data_dir.clone(), None, None, cx)
            .unwrap();
        this.set_sidebar_group_collapsed(SidebarGroup::Terminals, false, cx);
        this.reveal_sidebar_terminal(id);
        cx.notify();
        id
    });
    cx.run_until_parked();
    move_pointer(cx, point(px(2.), px(200.)));
    let row = leaked(format!("sidebar-terminal-{terminal}"));
    let outside = point(px(800.), px(200.));
    let open_menu = |cx: &mut gpui::VisualTestContext| {
        let center = cx.debug_bounds(row).expect("terminal row").center();
        move_pointer(cx, center);
        cx.simulate_mouse_down(center, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(center, MouseButton::Right, Modifiers::none());
        move_pointer(cx, outside);
        let menu = cx.update(|_, cx| {
            fixture.view.update(cx, |this, cx| {
                this.menu_handle(format!("terminal-{terminal}"), cx)
            })
        });
        assert!(menu.is_open());
        cx.update(|window, cx| window.focus(menu.focus_handle(), cx));
    };

    open_menu(cx);
    cx.simulate_keystrokes("home down enter");
    assert!(cx.read(|app| fixture.view.read(app).terminal_records[&terminal].pinned));
    assert!(cx.debug_bounds(row).is_some(), "pinning hid the peek");

    open_menu(cx);
    cx.simulate_keystrokes("home enter");
    assert_eq!(
        cx.read(|app| fixture.view.read(app).terminal_rename),
        Some(terminal)
    );
    assert!(cx.debug_bounds(row).is_some(), "rename hid the editor");
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    assert!(
        cx.debug_bounds(row).is_none(),
        "rename kept the peek after cancel"
    );
}

/// The eye only measures open once the header group is hovered — hover the
/// header first, then the revealed control.
fn click_eye(
    cx: &mut gpui::VisualTestContext,
    group: SidebarGroup,
    occurrence: usize,
    index: usize,
) {
    let header = header_center(cx, group, occurrence);
    move_pointer(cx, header);
    let eye = eye_center(cx, group, index);
    move_pointer(cx, eye);
    cx.simulate_click(eye, Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn click_engagement_survives_member_rows_and_drops_on_foreign_and_outside(
    cx: &mut gpui::TestAppContext,
) {
    let (fixture, cx) = open_waku_fixture(cx);
    let rows = painted_rows(&fixture.view, cx);
    let outcomes = header_row_indexes(&rows, SidebarGroup::Outcomes);
    assert_eq!(outcomes.len(), 2, "fixture rows: {rows:?}");

    // Hover alone must not engage the group, even on repeated entry.
    for _ in 0..2 {
        let header = header_center(cx, SidebarGroup::Outcomes, 0);
        move_pointer(cx, header);
        let eye = eye_center(cx, SidebarGroup::Outcomes, outcomes[0]);
        move_pointer(cx, eye);
        assert_eq!(
            engaged_alt(&fixture.view, cx),
            None,
            "hover engaged the eye"
        );
        move_pointer(cx, header);
    }
    // Clicking engages until the pointer leaves the group.
    click_eye(cx, SidebarGroup::Outcomes, 0, outcomes[0]);
    let engaged = engaged_alt(&fixture.view, cx).expect("eye click did not engage");
    assert_eq!(engaged.row, outcomes[0]);
    assert_eq!(engaged.group, SidebarGroup::Outcomes);
    assert!(!engaged.sticky);

    // The pointer may descend into the group's own member rows — the arm
    // lives while the pointer stays inside the group so the revealed
    // controls remain reachable.
    {
        let p = employee_row_center(cx, fixture.sessions.boss1_employee.id);
        move_pointer(cx, p);
    }
    assert_eq!(
        engaged_alt(&fixture.view, cx),
        Some(engaged),
        "arm dropped inside its own member row"
    );

    // A row outside the group ends a hover arm on entry.
    {
        let p = session_row_center(cx, fixture.sessions.today.id);
        move_pointer(cx, p);
    }
    assert_eq!(
        engaged_alt(&fixture.view, cx),
        None,
        "arm survived a foreign row"
    );

    // Re-arm, then leave the history region entirely — same release.
    click_eye(cx, SidebarGroup::Outcomes, 0, outcomes[0]);
    assert!(engaged_alt(&fixture.view, cx).is_some());
    move_pointer(cx, point(px(800.0), px(500.0)));
    assert_eq!(
        engaged_alt(&fixture.view, cx),
        None,
        "arm survived leaving the sidebar history region"
    );
}

#[gpui::test]
fn second_click_releases_engagement_and_hover_does_not_rearm(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = open_waku_fixture(cx);
    let rows = painted_rows(&fixture.view, cx);
    let outcomes = header_row_indexes(&rows, SidebarGroup::Outcomes);
    assert_eq!(outcomes.len(), 2, "fixture rows: {rows:?}");

    click_eye(cx, SidebarGroup::Outcomes, 0, outcomes[0]);
    assert!(engaged_alt(&fixture.view, cx).is_some());
    let eye = eye_center(cx, SidebarGroup::Outcomes, outcomes[0]);
    cx.simulate_click(eye, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        engaged_alt(&fixture.view, cx),
        None,
        "second click kept engagement"
    );

    let header = header_center(cx, SidebarGroup::Outcomes, 0);
    move_pointer(cx, header);
    let eye = eye_center(cx, SidebarGroup::Outcomes, outcomes[0]);
    move_pointer(cx, eye);
    assert_eq!(
        engaged_alt(&fixture.view, cx),
        None,
        "hover rearmed after toggle off"
    );
}

#[gpui::test]
fn keyboard_pins_and_releases_the_focused_control(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = open_waku_fixture(cx);
    let rows = painted_rows(&fixture.view, cx);
    let outcomes = header_row_indexes(&rows, SidebarGroup::Outcomes);
    assert_eq!(outcomes.len(), 2, "fixture rows: {rows:?}");

    let focus = cx.read(|app| {
        view_focus_for(&fixture.view, app, SidebarGroup::Outcomes, 0)
    });
    cx.update(|window, cx| window.focus(&focus, cx));
    cx.run_until_parked();

    cx.simulate_keystrokes("enter");
    let engaged = engaged_alt(&fixture.view, cx).expect("Enter did not pin");
    assert_eq!(engaged.row, outcomes[0]);
    assert!(engaged.sticky);

    cx.simulate_keystrokes("enter");
    assert_eq!(engaged_alt(&fixture.view, cx), None, "second Enter kept the pin");

    cx.simulate_keystrokes("space");
    let engaged = engaged_alt(&fixture.view, cx).expect("Space did not pin");
    assert!(engaged.sticky);

    cx.simulate_keystrokes("escape");
    assert_eq!(
        engaged_alt(&fixture.view, cx),
        None,
        "Escape did not release the keyboard pin"
    );
}

fn view_focus_for(
    view: &Entity<Waku>,
    app: &App,
    group: SidebarGroup,
    occurrence: usize,
) -> FocusHandle {
    view.read(app)
        .sidebar_group_alt_focuses
        .borrow()
        .get(&(group, occurrence))
        .unwrap_or_else(|| panic!("no focus handle for {group:?} occurrence {occurrence}"))
        .clone()
}

#[gpui::test]
fn draft_preview_expands_the_task_row_and_keeps_its_details(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = open_waku_fixture(cx);
    let task = &fixture.sessions.today;
    let original = bounds_of(cx, format!("session-row-{}", task.id));
    fixture.view.update(cx, |this, cx| {
        this.request_session_activation(
            fixture.sessions.yesterday.id,
            SessionActivationTransition::Visit,
            cx,
        );
        this.state.sidebar_composer_drafts = true;
        this.composer_drafts.set(
            crate::persistence::ComposerDraftKey::for_session(task),
            crate::persistence::ComposerDraft {
                text: "A long draft spanning multiple lines\n".repeat(10),
                ..Default::default()
            },
        );
        cx.notify();
    });
    cx.run_until_parked();

    let id = task.id;
    let row = bounds_of(cx, format!("session-row-{id}"));
    let title = bounds_of(cx, format!("session-title-{id}"));
    let draft = bounds_of(cx, format!("session-draft-{id}"));
    let age = bounds_of(cx, format!("session-time-{id}-age"));
    assert!(draft.top() >= title.bottom());
    assert!(row.size.height > original.size.height);
    assert!(draft.bottom() <= age.top());
    assert!(age.bottom() <= row.bottom());
    fixture.view.update(cx, |this, cx| {
        this.request_session_activation(id, SessionActivationTransition::Visit, cx);
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(
        bounds_of(cx, format!("session-row-{id}")).size.height,
        original.size.height
    );
}

#[gpui::test]
fn physical_option_applies_every_group_while_a_local_arm_scopes(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = open_waku_fixture(cx);
    let rows = painted_rows(&fixture.view, cx);
    let today = fixture.sessions.today.id;
    let yesterday = fixture.sessions.yesterday.id;
    let today_headers = header_row_indexes(&rows, SidebarGroup::Date(SessionDateGroup::Today));
    assert_eq!(today_headers.len(), 1, "fixture rows: {rows:?}");

    // Resting state: relative ages, not dates.
    assert!(
        cx.debug_bounds(leaked(format!("session-time-{today}-age")))
            .is_some(),
        "resting row did not paint a relative age"
    );

    // Physical hold: every group's rows substitute dates after the peek
    // delay. The modifiers-changed listeners ride the focus dispatch path,
    // which only reaches the root element once something is focused —
    // production always has focus, so give the eye control the focus it
    // would have after an interaction.
    let focus = cx.read(|app| {
        view_focus_for(&fixture.view, app, SidebarGroup::Outcomes, 0)
    });
    cx.update(|window, cx| window.focus(&focus, cx));
    cx.run_until_parked();
    cx.simulate_modifiers_change(Modifiers {
        alt: true,
        ..Modifiers::none()
    });
    // The peek delay is a background-executor timer; parked pumps leave the
    // fake clock still, so the hold only latches once it is advanced.
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(
        cx.read(|app| fixture.view.read(app).sidebar_alt_held),
        "Option hold did not latch after the peek delay"
    );
    for id in [today, yesterday] {
        assert!(
            cx.debug_bounds(leaked(format!("session-time-{id}-date")))
                .is_some(),
            "Option hold did not substitute the calendar date on {id}"
        );
    }
    cx.simulate_modifiers_change(Modifiers::none());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(leaked(format!("session-time-{today}-age")))
            .is_some(),
        "releasing Option left dates substituted"
    );

    // Group-local arm: only the armed group's members substitute.
    let outcomes = header_row_indexes(&rows, SidebarGroup::Outcomes);
    let index = *today_headers.first().unwrap();
    let group = SidebarGroup::Date(SessionDateGroup::Today);
    click_eye(cx, group, 0, index);
    assert_eq!(
        engaged_alt(&fixture.view, cx).map(|alt| alt.row),
        Some(index)
    );
    assert!(
        cx.debug_bounds(leaked(format!("session-time-{today}-date")))
            .is_some(),
        "armed group's member did not substitute the calendar date"
    );
    assert!(
        cx.debug_bounds(leaked(format!("session-time-{yesterday}-age")))
            .is_some(),
        "group-local arm leaked the date substitution into a sibling group"
    );
    let _ = outcomes;
}

#[gpui::test]
fn each_boss_section_arms_independently(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = open_waku_fixture(cx);
    let rows = painted_rows(&fixture.view, cx);
    let outcomes = header_row_indexes(&rows, SidebarGroup::Outcomes);
    assert_eq!(outcomes.len(), 2, "fixture rows: {rows:?}");

    // Boss two's eye engages boss two's header — the fix's occurrence
    // identity means the twin's handle and hover group are distinct.
    click_eye(cx, SidebarGroup::Outcomes, 1, outcomes[1]);
    let engaged = engaged_alt(&fixture.view, cx).expect("second boss's eye did not arm");
    assert_eq!(
        engaged.row, outcomes[1],
        "engagement landed on the first boss's header row instead"
    );

    click_eye(cx, SidebarGroup::Outcomes, 1, outcomes[1]);
    assert_eq!(engaged_alt(&fixture.view, cx), None);

    // Each boss's focus handle is a distinct registration — keyboard focus
    // on the second must pin the second.
    let focus = cx.read(|app| view_focus_for(&fixture.view, app, SidebarGroup::Outcomes, 1));
    cx.update(|window, cx| window.focus(&focus, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    let engaged = engaged_alt(&fixture.view, cx).expect("keyboard pin missed");
    assert_eq!(engaged.row, outcomes[1]);
    assert!(engaged.sticky);
    cx.simulate_keystrokes("escape");
    assert_eq!(engaged_alt(&fixture.view, cx), None);
}

#[gpui::test]
fn selection_rebuild_and_deactivation_each_end_the_engagement(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = open_waku_fixture(cx);
    let rows = painted_rows(&fixture.view, cx);
    let outcomes = header_row_indexes(&rows, SidebarGroup::Outcomes);
    assert_eq!(outcomes.len(), 2, "fixture rows: {rows:?}");

    // Selection change: engage, then choose a task — the engagement ends.
    click_eye(cx, SidebarGroup::Outcomes, 0, outcomes[0]);
    assert!(engaged_alt(&fixture.view, cx).is_some());
    let today_row = session_row_center(cx, fixture.sessions.today.id);
    cx.simulate_click(today_row, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        engaged_alt(&fixture.view, cx),
        None,
        "selecting a task kept the pinned engagement"
    );

    // A rebuilt snapshot that no longer has the header at the stored index
    // drops the engagement rather than drifting onto a row it did not arm.
    click_eye(cx, SidebarGroup::Outcomes, 0, outcomes[0]);
    assert!(engaged_alt(&fixture.view, cx).is_some());
    fixture.view.update(cx, |this, cx| {
        // Dropping the Local boss removes its whole section — the armed
        // header's stored index no longer lands on its group.
        this.boss_ui.hosts.retain(|key| *key != DaemonKey::Local);
        this.boss_ui.states.remove(&DaemonKey::Local);
        this.sidebar_rows_fingerprint.set(None);
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(
        engaged_alt(&fixture.view, cx),
        None,
        "stale engagement survived a regrouping rebuild"
    );

    // Window deactivation: no modifiers-changed event arrives, so the hold
    // and the engagement end together.
    cx.run_until_parked();
    let rows = painted_rows(&fixture.view, cx);
    let outcomes = header_row_indexes(&rows, SidebarGroup::Outcomes);
    click_eye(cx, SidebarGroup::Outcomes, 0, outcomes[0]);
    cx.simulate_modifiers_change(Modifiers {
        alt: true,
        ..Modifiers::none()
    });
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(engaged_alt(&fixture.view, cx).is_some());
    assert!(cx.read(|app| fixture.view.read(app).sidebar_alt_held));
    // No public test API marks a window active, so `deactivate_window` is a
    // no-op here — drive the deactivation handler directly; the platform
    // wiring is `observe_window_activation` → this handler.
    fixture.view.update(cx, |this, cx| {
        this.sidebar_shortcuts_window_deactivated(cx)
    });
    cx.run_until_parked();
    assert_eq!(
        engaged_alt(&fixture.view, cx),
        None,
        "deactivation kept the engagement"
    );
    assert!(
        !cx.read(|app| fixture.view.read(app).sidebar_alt_held),
        "deactivation kept the Option hold latched"
    );
}

#[gpui::test]
fn sidebar_keeps_latest_unpinned_task_at_bottom_while_pinned_overflows(
    cx: &mut gpui::TestAppContext,
) {
    let (fixture, cx) = open_waku_fixture(cx);
    let view = &fixture.view;
    let project = fixture.sessions.project.id;
    let updated = fixture.sessions.today.id;
    let created = fixture.sessions.yesterday.id;
    let now = unix_time();
    assert!(cx.debug_bounds("sidebar-sticky-task").is_none());
    let full_viewport = cx.read(|app| view.read(app).sidebar_list_state.viewport_bounds());
    view.update(cx, |this, cx| {
        this.state.sidebar_grouping = SidebarGrouping::Project;
        this.state.sidebar_ordering = SidebarOrdering::LastUpdated;
        for (id, created_at) in [(updated, now - 180), (created, now - 30)] {
            let session = this.state.sessions.iter_mut().find(|s| s.id == id).unwrap();
            session.created_at = created_at;
        }
        this.state.sessions.extend((0..48).map(|_| {
            let mut session = fixture_session(project, "pinned task", now - 120);
            session.pinned_at = Some(now);
            session
        }));
        this.set_sidebar_group_collapsed(SidebarGroup::Pinned, false, cx);
        cx.notify();
    });
    cx.run_until_parked();

    for (ordering, expected) in [
        (SidebarOrdering::LastUpdated, updated),
        (SidebarOrdering::LastCreated, created),
    ] {
        view.update(cx, |this, cx| {
            this.state.sidebar_ordering = ordering;
            cx.notify();
        });
        cx.run_until_parked();
        let sticky = bounds_of(cx, "sidebar-sticky-task".into());
        let row = bounds_of(cx, format!("session-row-{expected}"));
        let header = bounds_of(
            cx,
            format!(
                "sidebar-group-toggle-{}-0",
                SidebarGroup::Project(project).element_key()
            ),
        );
        let viewport = cx.read(|app| view.read(app).sidebar_list_state.viewport_bounds());
        assert_eq!(viewport, full_viewport);
        assert_eq!(sticky.bottom(), viewport.bottom());
        assert!(header.top() >= sticky.top() && header.bottom() <= row.top());
        assert!(row.bottom() <= sticky.bottom());
    }

    let position = session_row_center(cx, created);
    cx.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(-4000.0))),
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("sidebar-sticky-task").is_none());
    let viewport = cx.read(|app| view.read(app).sidebar_list_state.viewport_bounds());
    assert_eq!(viewport, full_viewport);
    assert!(
        cx.debug_bounds(leaked(format!("session-row-{created}")))
            .is_some()
    );
}

#[gpui::test]
fn sidebar_sticks_the_active_task_at_the_edge_until_revealed(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = open_waku_fixture(cx);
    let view = &fixture.view;
    let project = fixture.sessions.project.id;
    let today = fixture.sessions.today.id;
    let yesterday = fixture.sessions.yesterday.id;
    let now = unix_time();
    let mut first = fixture_session(project, "first pinned task", now);
    first.pinned_at = Some(now);
    let first_id = first.id;
    fixture
        .daemon
        .sessions
        .lock()
        .unwrap()
        .insert(first_id, first.clone());
    view.update(cx, |this, cx| {
        this.state.sidebar_grouping = SidebarGrouping::Project;
        this.state.sidebar_ordering = SidebarOrdering::LastUpdated;
        this.state.sessions.push(first);
        this.state.sessions.extend((0..48).map(|_| {
            let mut session = fixture_session(project, "pinned task", now - 120);
            session.pinned_at = Some(now - 120);
            session
        }));
        this.set_sidebar_group_collapsed(SidebarGroup::Pinned, false, cx);
        cx.notify();
    });
    cx.run_until_parked();

    let scroll_top = |cx: &mut gpui::VisualTestContext| {
        cx.read(|app| {
            let top = view.read(app).sidebar_list_state.logical_scroll_top();
            (top.item_ix, top.offset_in_item)
        })
    };
    let viewport = |cx: &mut gpui::VisualTestContext| {
        cx.read(|app| view.read(app).sidebar_list_state.viewport_bounds())
    };
    let activate = |id, cx: &mut gpui::VisualTestContext| {
        view.update(cx, |this, cx| {
            this.request_session_activation(id, SessionActivationTransition::Visit, cx);
        });
        cx.run_until_parked();
    };

    let full_viewport = viewport(cx);
    let first_row = bounds_of(cx, format!("session-row-{first_id}"));
    assert!(cx.debug_bounds("sidebar-sticky-task").is_some());

    let top = scroll_top(cx);
    activate(yesterday, cx);
    assert_eq!(scroll_top(cx), top);
    assert_eq!(viewport(cx), full_viewport);
    assert!(cx.debug_bounds("sidebar-sticky-task").is_none());
    let below = bounds_of(cx, "sidebar-active-below".into());
    let row = bounds_of(cx, format!("session-row-{yesterday}"));
    assert_eq!(below.bottom(), full_viewport.bottom());
    assert!(row.top() >= below.top() && row.bottom() <= below.bottom());

    activate(today, cx);
    assert_eq!(scroll_top(cx), top);
    assert_eq!(viewport(cx), full_viewport);
    assert!(cx.debug_bounds("sidebar-sticky-task").is_none());
    let offscreen_row = bounds_of(cx, format!("session-row-{today}"));
    cx.simulate_click(offscreen_row.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("sidebar-active-below").is_none());
    let row = bounds_of(cx, format!("session-row-{today}"));
    assert!(row.top() >= viewport(cx).top());
    assert_eq!(row.bottom(), offscreen_row.bottom());
    assert_eq!(row.size, offscreen_row.size);
    assert_eq!(row.left(), offscreen_row.left());

    // Scroll into the pinned group so the first pinned task is above the
    // viewport and the latest unpinned task can occupy the bottom edge again.
    view.update(cx, |this, cx| {
        let first_index = sidebar::sidebar_session_row_index(&this.sidebar_rows_cached(), first_id)
            .expect("first pinned task should be in the list");
        this.sidebar_list_state.scroll_to(ListOffset {
            item_ix: first_index + 4,
            offset_in_item: px(5.0),
        });
        cx.notify();
    });
    cx.run_until_parked();
    let top = scroll_top(cx);
    activate(first_id, cx);
    assert_eq!(scroll_top(cx), top);
    assert_eq!(viewport(cx), full_viewport);
    assert!(cx.debug_bounds("sidebar-active-below").is_none());
    assert!(cx.debug_bounds("sidebar-sticky-task").is_some());
    let above = bounds_of(cx, "sidebar-active-above".into());
    assert_eq!(above.top(), full_viewport.top());
    let row = bounds_of(cx, format!("session-row-{first_id}"));
    assert_eq!(row.size, first_row.size);
    assert_eq!(row.left(), first_row.left());
    assert!(row.top() >= above.top() && row.bottom() <= above.bottom());

    let focus = view.update(cx, |this, cx| {
        this.menu_handle(format!("session-{first_id}"), cx)
            .trigger_focus_handle()
            .clone()
    });
    cx.update(|window, cx| window.focus(&focus, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(cx.debug_bounds("sidebar-active-above").is_none());
    let row = bounds_of(cx, format!("session-row-{first_id}"));
    assert_eq!(row.top(), above.top());
    assert!(row.bottom() <= viewport(cx).bottom());
}

#[gpui::test]
fn pinned_older_tasks_refold_after_inactivity_or_closing_the_group(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = open_waku_fixture(cx);
    let view = &fixture.view;
    let group = SidebarGroup::Pinned;
    let recent = fixture.sessions.today.id;
    let older = fixture.sessions.yesterday.id;
    let project_id = fixture.sessions.project.id;
    let now = unix_time();
    view.update(cx, |this, cx| {
        this.state.sidebar_grouping = SidebarGrouping::Project;
        this.state.sidebar_ordering = SidebarOrdering::LastUpdated;
        for (id, updated_at, created_at) in [
            (recent, now - 60, now - 2 * 86_400),
            (older, now - 3 * 86_400, now - 3 * 86_400),
        ] {
            let session = this.state.sessions.iter_mut().find(|s| s.id == id).unwrap();
            session.pinned_at = Some(now);
            session.created_at = created_at;
            session.last_reply_at = Some(updated_at);
        }
        this.state.sessions.extend((1..=5).map(|offset| {
            let mut session = fixture_session(project_id, "Pinned task", now - offset);
            session.pinned_at = Some(now);
            session.created_at = now - 2 * 86_400;
            session
        }));
        cx.notify();
    });
    cx.run_until_parked();
    let rows = painted_rows(view, cx);
    assert!(rows.contains(&SidebarRow::Session(recent)));
    assert!(!rows.contains(&SidebarRow::Session(older)));
    assert!(rows.contains(&SidebarRow::ShowOlderTasks(group, 1)));

    for (status, visible) in [(SessionStatus::Working, true), (SessionStatus::Idle, false)] {
        view.update(cx, |this, cx| {
            let session = this
                .state
                .sessions
                .iter_mut()
                .find(|s| s.id == older)
                .unwrap();
            session.status = status;
            cx.notify();
        });
        cx.run_until_parked();
        let rows = painted_rows(view, cx);
        assert_eq!(rows.contains(&SidebarRow::Session(older)), visible);
        assert_eq!(
            rows.contains(&SidebarRow::ShowOlderTasks(group, 1)),
            !visible
        );
    }

    view.update(cx, |this, cx| {
        this.state.sidebar_ordering = SidebarOrdering::LastCreated;
        cx.notify();
    });
    cx.run_until_parked();
    let rows = painted_rows(view, cx);
    assert!(!rows.contains(&SidebarRow::Session(recent)));
    assert!(rows.contains(&SidebarRow::ShowOlderTasks(group, 2)));

    let show_older_focus =
        cx.read(|app| view.read(app).sidebar_show_more_focuses.borrow()[&group].clone());
    cx.update(|window, cx| window.focus(&show_older_focus, cx));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(painted_rows(view, cx).contains(&SidebarRow::Session(older)));

    cx.executor().advance_clock(Duration::from_secs(14 * 60));
    cx.simulate_keystrokes("tab");
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert!(painted_rows(view, cx).contains(&SidebarRow::Session(older)));
    cx.executor().advance_clock(Duration::from_secs(14 * 60));
    cx.run_until_parked();
    let rows = painted_rows(view, cx);
    assert!(!rows.contains(&SidebarRow::Session(older)));
    assert!(rows.contains(&SidebarRow::ShowOlderTasks(group, 2)));

    cx.update(|window, cx| window.focus(&show_older_focus, cx));
    cx.simulate_keystrokes("space");
    cx.run_until_parked();
    assert!(painted_rows(view, cx).contains(&SidebarRow::Session(older)));
    let header = header_center(cx, group, 0);
    cx.simulate_click(header, Modifiers::none());
    cx.run_until_parked();
    let header = header_center(cx, group, 0);
    cx.simulate_click(header, Modifiers::none());
    cx.run_until_parked();
    let rows = painted_rows(view, cx);
    assert!(!rows.contains(&SidebarRow::Session(older)));
    assert!(rows.contains(&SidebarRow::ShowOlderTasks(group, 2)));
}

#[gpui::test]
fn dormant_older_tasks_refold_after_revealing_a_selected_task(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = open_waku_fixture(cx);
    let view = &fixture.view;
    let group = SidebarGroup::Dormant;
    let recent = fixture.sessions.today.id;
    let older = fixture.sessions.yesterday.id;
    let now = unix_time();
    let project_id = fixture.sessions.today.project_id;
    let dormant_sessions: Vec<_> = (1..=19)
        .map(|offset| {
            let mut session = fixture_session(project_id, "Dormant task", now - 86_400 - offset);
            session.dormant_at = Some(now);
            session.updated_at = now;
            session
        })
        .collect();
    let visible_older = dormant_sessions[0].id;
    view.update(cx, |this, cx| {
        this.state.sidebar_grouping = SidebarGrouping::Date;
        this.state.sidebar_ordering = SidebarOrdering::LastUpdated;
        for (id, last_reply_at) in [(recent, now - 60), (older, now - 2 * 86_400)] {
            let session = this.state.sessions.iter_mut().find(|s| s.id == id).unwrap();
            session.dormant_at = Some(now);
            session.updated_at = now;
            session.last_reply_at = Some(last_reply_at);
        }
        this.state.sessions.extend(dormant_sessions);
        this.set_sidebar_group_collapsed(group, false, cx);
    });
    cx.run_until_parked();
    let rows = painted_rows(view, cx);
    assert!(rows.contains(&SidebarRow::Session(recent)));
    assert!(rows.contains(&SidebarRow::Session(visible_older)));
    assert!(!rows.contains(&SidebarRow::Session(older)));
    assert!(rows.contains(&SidebarRow::ShowOlderTasks(group, 1)));

    view.update(cx, |this, cx| {
        this.reveal_landed_or_dormant_sidebar_session(visible_older, cx)
    });
    cx.run_until_parked();
    assert!(painted_rows(view, cx).contains(&SidebarRow::ShowOlderTasks(group, 1)));

    view.update(cx, |this, cx| {
        this.reveal_landed_or_dormant_sidebar_session(older, cx)
    });
    cx.run_until_parked();
    assert!(painted_rows(view, cx).contains(&SidebarRow::Session(older)));

    cx.executor().advance_clock(Duration::from_secs(15 * 60));
    cx.run_until_parked();
    let rows = painted_rows(view, cx);
    assert!(rows.contains(&SidebarRow::Session(recent)));
    assert!(!rows.contains(&SidebarRow::Session(older)));
    assert!(rows.contains(&SidebarRow::ShowOlderTasks(group, 1)));
}

#[gpui::test]
fn weekly_recap_dismisses_with_escape_and_done(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = open_waku_fixture(cx);
    let view = fixture.view.clone();
    for key in ["escape", "enter"] {
        cx.update(|window, cx| view.update(cx, |this, cx| this.open_weekly(window, cx)));
        cx.run_until_parked();
        assert!(cx.read(|app| view.read(app).weekly.dialog.is_some()));
        cx.simulate_keystrokes(key);
        assert!(cx.read(|app| view.read(app).weekly.dialog.is_none()), "{key}");
    }
}

#[gpui::test]
fn command_palette_tasks_show_reply_age_without_sidebar_controls(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = open_waku_fixture(cx);
    let today = fixture.sessions.today.id;
    let pin = leaked(format!("session-pin-{today}"));
    let archive = leaked(format!("session-archive-{today}"));
    assert!(cx.debug_bounds(pin).is_some());
    assert!(cx.debug_bounds(archive).is_some());
    fixture.view.update(cx, |this, cx| {
        this.sidebar_visible = false;
        cx.notify();
    });
    cx.run_until_parked();
    let age = leaked(format!("session-time-{today}-age"));
    assert!(cx.debug_bounds(age).is_none());

    cx.update(|window, cx| {
        fixture.view.update(cx, |this, cx| {
            this.toggle_command_palette_action(&ToggleCommandPalette, window, cx);
        });
    });
    for _ in 0..2 {
        cx.run_until_parked();
        cx.update(|window, cx| window.simulate_next_frame(cx));
    }
    cx.simulate_input("today task");
    cx.run_until_parked();

    let title = cx
        .debug_bounds(leaked(format!("session-title-{today}")))
        .unwrap();
    let time = cx
        .debug_bounds(age)
        .expect("palette should show the last reply age");
    assert!(time.top() >= title.bottom());
    assert!(cx.debug_bounds(pin).is_none());
    assert!(cx.debug_bounds(archive).is_none());

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds(age).is_none());
}
