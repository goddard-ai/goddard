//! Behavioral checks for isolation and overload at the real dispatcher boundary.
use super::*;
use waku_protocol::model::ProviderKind;

struct SlowBackend {
    started: Sender<()>,
    release: Receiver<()>,
}

impl Backend for SlowBackend {
    fn handle(
        &self,
        request: Request,
        _: EventSink,
        _: Option<Uuid>,
    ) -> anyhow::Result<ResponsePayload> {
        let held_archive_work = matches!(
            &request.command,
            Command::Workspace {
                operation: WorkspaceOperation::CaptureRef { cwd, .. }
                    | WorkspaceOperation::InspectArchivePreview { cwd, .. }
            } if cwd == std::path::Path::new("held-worktree")
        );
        if held_archive_work
            || matches!(
                request.command,
                Command::ProbeFriend { .. }
                    | Command::ProbeProvider { .. }
                    | Command::FetchPlanUsage { .. }
                    | Command::LoadUsageHistory { .. }
                    | Command::RefreshSessionHistory { .. }
                    | Command::Evaluate { .. }
                    | Command::GetWhistleStatus
                    | Command::SendFriendRequest { .. }
                    | Command::SendFileToFriend { .. }
                    | Command::FriendStatus { .. }
                    | Command::SendMessageToFriend { .. }
                    | Command::GetFriendSessions { .. }
                    | Command::WatchFriendSession { .. }
                    | Command::SandboxSignIn { .. }
                    | Command::Workspace {
                        operation: WorkspaceOperation::ListPullRequests { .. }
                            | WorkspaceOperation::FetchUpstream { .. }
                            | WorkspaceOperation::ListProjectFiles { .. }
                            | WorkspaceOperation::DiscoverSlashCommands { .. }
                            | WorkspaceOperation::RemoveWorktree { .. }
                            | WorkspaceOperation::CaptureTurn { .. }
                            | WorkspaceOperation::ListNotifications { .. }
                    }
            )
        {
            self.started.send(())?;
            self.release.recv()?;
        }
        Ok(ResponsePayload::Ack)
    }
}

// Dropping every release sender wakes blocked workers even if a check panics.
fn fixture() -> (RequestDispatcher, Receiver<()>, Sender<()>) {
    let (started, started_rx) = unbounded();
    let (release, release_rx) = unbounded();
    let dispatcher = RequestDispatcher::new(
        Arc::new(SlowBackend {
            started,
            release: release_rx,
        }),
        Arc::new(Hub::default()),
    );
    (dispatcher, started_rx, release)
}

fn dispatch(
    dispatcher: &RequestDispatcher,
    command: Command,
    outgoing: &Sender<ServerMessage>,
) -> Uuid {
    let request_id = Uuid::new_v4();
    dispatcher.dispatch(
        Request {
            request_id,
            session_id: Uuid::new_v4(),
            runtime_id: Uuid::nil(),
            command,
        },
        outgoing.clone(),
        0,
        None,
    );
    request_id
}

fn percentile(samples: &mut [Duration], percentile: usize) -> Duration {
    samples.sort_unstable();
    samples[(samples.len() * percentile).div_ceil(100).saturating_sub(1)]
}

#[test]
fn archive_snapshot_backlog_leaves_checkout_status_and_rewind_backup_responsive() {
    assert_archive_work_leaves_checkout_and_rewind_responsive(|| WorkspaceOperation::CaptureRef {
        cwd: "held-worktree".into(),
        git_ref: waku_protocol::checkpoint::archive_ref(Uuid::new_v4()),
    });
}

#[test]
fn dormant_archive_checks_leave_foreground_git_responsive() {
    assert_archive_work_leaves_checkout_and_rewind_responsive(|| {
        WorkspaceOperation::InspectArchivePreview {
            cwd: "held-worktree".into(),
            base: None,
            eligibility_only: true,
        }
    });
}

#[test]
fn manual_archive_previews_leave_new_turns_and_health_responsive() {
    assert_backlog_leaves_workspace_and_health_responsive(
        Command::Workspace {
            operation: WorkspaceOperation::InspectArchivePreview {
                cwd: "held-worktree".into(),
                base: None,
                eligibility_only: false,
            },
        },
        ARCHIVE_PREVIEW_WORKERS,
    );
}

#[test]
fn worktree_removals_leave_workspace_and_health_responsive() {
    assert_backlog_leaves_workspace_and_health_responsive(
        Command::Workspace {
            operation: WorkspaceOperation::RemoveWorktree {
                path: "held-worktree".into(),
                force: true,
            },
        },
        WORKTREE_REMOVAL_WORKERS,
    );
}

#[test]
fn completed_turn_checkpoints_leave_new_turns_and_health_responsive() {
    assert_backlog_leaves_workspace_and_health_responsive(
        Command::Workspace {
            operation: WorkspaceOperation::CaptureTurn {
                cwd: "held-worktree".into(),
                session_id: Uuid::new_v4(),
                turn_count: 1,
                untouched: false,
                identity: None,
            },
        },
        TURN_CHECKPOINT_WORKERS,
    );
}

#[test]
fn notification_polls_leave_new_turns_and_health_responsive() {
    assert_backlog_leaves_workspace_and_health_responsive(
        Command::Workspace {
            operation: WorkspaceOperation::ListNotifications {
                all: false,
                etag: None,
                if_modified_since: None,
            },
        },
        NOTIFICATION_POLL_WORKERS,
    );
}

fn assert_archive_work_leaves_checkout_and_rewind_responsive(
    background_operation: impl Fn() -> WorkspaceOperation,
) {
    let (dispatcher, started, release) = fixture();
    let (outgoing, replies) = unbounded();
    let background: HashSet<_> = (0..=ARCHIVE_SNAPSHOT_WORKERS)
        .map(|_| {
            dispatch(
                &dispatcher,
                Command::Workspace {
                    operation: background_operation(),
                },
                &outgoing,
            )
        })
        .collect();
    for _ in 0..ARCHIVE_SNAPSHOT_WORKERS {
        started.recv_timeout(Duration::from_secs(1)).unwrap();
    }
    for operation in [
        WorkspaceOperation::InspectArchivePreview {
            cwd: "interactive-worktree".into(),
            base: None,
            eligibility_only: false,
        },
        WorkspaceOperation::InspectCheckoutStatus {
            cwd: "interactive-worktree".into(),
            base: None,
        },
        WorkspaceOperation::CaptureRef {
            cwd: "interactive-worktree".into(),
            git_ref: format!(
                "refs/waku/revert-backup-{}-{}",
                Uuid::new_v4(),
                Uuid::new_v4()
            ),
        },
    ] {
        let id = dispatch(&dispatcher, Command::Workspace { operation }, &outgoing);
        assert!(matches!(
            replies.recv_timeout(Duration::from_secs(1)).unwrap(),
            ServerMessage::Response { request_id, outcome: ResponseOutcome::Ok { .. } }
                if request_id == id
        ));
    }
    for _ in &background {
        release.send(()).unwrap();
    }
    let settled: HashSet<_> = (0..background.len())
        .map(
            |_| match replies.recv_timeout(Duration::from_secs(1)).unwrap() {
                ServerMessage::Response {
                    request_id,
                    outcome: ResponseOutcome::Ok { .. },
                } => request_id,
                other => panic!("unexpected archive response: {other:?}"),
            },
        )
        .collect();
    assert_eq!(settled, background);
}

#[test]
fn pull_request_backlog_leaves_checkout_status_responsive() {
    let (dispatcher, started, release) = fixture();
    let (outgoing, replies) = unbounded();
    let lookups: HashSet<_> = (0..HEAVY_REQUEST_WORKERS)
        .map(|index| {
            dispatch(
                &dispatcher,
                Command::Workspace {
                    operation: WorkspaceOperation::ListPullRequests {
                        cwd: "sidebar-worktree".into(),
                        head_branch: format!("fixture-{index}"),
                    },
                },
                &outgoing,
            )
        })
        .collect();
    for _ in 0..PULL_REQUEST_LOOKUP_WORKERS {
        started.recv_timeout(Duration::from_secs(1)).unwrap();
    }
    let status = dispatch(
        &dispatcher,
        Command::Workspace {
            operation: WorkspaceOperation::InspectCheckoutStatus {
                cwd: "interactive-worktree".into(),
                base: None,
            },
        },
        &outgoing,
    );
    assert!(matches!(
        replies.recv_timeout(Duration::from_secs(1)).unwrap(),
        ServerMessage::Response { request_id, outcome: ResponseOutcome::Ok { .. } }
            if request_id == status
    ));
    for _ in &lookups {
        release.send(()).unwrap();
    }
    let settled: HashSet<_> = (0..lookups.len())
        .map(
            |_| match replies.recv_timeout(Duration::from_secs(1)).unwrap() {
                ServerMessage::Response {
                    request_id,
                    outcome: ResponseOutcome::Ok { .. },
                } => request_id,
                other => panic!("unexpected pull-request response: {other:?}"),
            },
        )
        .collect();
    assert_eq!(lookups, settled);
}

#[test]
fn provider_backlogs_leave_workspace_and_health_responsive() {
    assert_backlog_leaves_workspace_and_health_responsive(
        Command::FetchPlanUsage {
            provider: ProviderKind::Grok,
            binary_override: None,
            cli_version: None,
        },
        PROVIDER_USAGE_WORKERS,
    );
    for (discover_models, probe_version, workers) in [
        (true, false, PROVIDER_PROBE_WORKERS),
        (false, true, PROVIDER_VERSION_WORKERS),
    ] {
        assert_backlog_leaves_workspace_and_health_responsive(
            Command::ProbeProvider {
                provider: ProviderKind::Codex,
                binary_override: None,
                discover_models,
                probe_version,
            },
            workers,
        );
    }
}

#[test]
fn automatic_upstream_fetches_leave_workspace_and_health_responsive() {
    assert_backlog_leaves_workspace_and_health_responsive(
        Command::Workspace {
            operation: WorkspaceOperation::FetchUpstream {
                cwd: "repository".into(),
                base: "main".into(),
            },
        },
        UPSTREAM_FETCH_WORKERS,
    );
}

#[test]
fn project_file_index_backlog_leaves_workspace_and_health_responsive() {
    assert_backlog_leaves_workspace_and_health_responsive(
        Command::Workspace {
            operation: WorkspaceOperation::ListProjectFiles {
                root: "repository".into(),
                cap: 100,
                listing: waku_protocol::workspace::ProjectFilesListing::WorkingTree,
            },
        },
        PROJECT_FILE_INDEX_WORKERS,
    );
}

#[test]
fn provider_history_backlog_leaves_workspace_and_health_responsive() {
    assert_backlog_leaves_workspace_and_health_responsive(
        Command::RefreshSessionHistory { windowed: false },
        PROVIDER_HISTORY_WORKERS,
    );
}

#[test]
fn slash_catalog_backlog_leaves_workspace_and_health_responsive() {
    assert_backlog_leaves_workspace_and_health_responsive(
        Command::Workspace {
            operation: WorkspaceOperation::DiscoverSlashCommands {
                provider: ProviderKind::Amp,
                project_root: "repository".into(),
                binary_override: None,
            },
        },
        SLASH_CATALOG_WORKERS,
    );
}

#[test]
fn version_checks_run_in_parallel_while_catalog_workers_are_busy() {
    let (dispatcher, started, release) = fixture();
    let (outgoing, replies) = unbounded();
    let probe = |discover_models, probe_version| Command::ProbeProvider {
        provider: ProviderKind::Grok,
        binary_override: None,
        discover_models,
        probe_version,
    };
    let mut expected: HashSet<_> = (0..PROVIDER_PROBE_WORKERS)
        .map(|_| dispatch(&dispatcher, probe(true, false), &outgoing))
        .collect();
    for _ in 0..PROVIDER_PROBE_WORKERS {
        started.recv_timeout(Duration::from_secs(1)).unwrap();
    }
    for _ in 0..2 {
        expected.insert(dispatch(&dispatcher, probe(false, true), &outgoing));
        started.recv_timeout(Duration::from_secs(1)).unwrap();
    }

    for _ in &expected {
        release.send(()).unwrap();
    }
    for _ in 0..expected.len() {
        let ServerMessage::Response {
            request_id,
            outcome: ResponseOutcome::Ok { .. },
        } = replies.recv_timeout(Duration::from_secs(1)).unwrap()
        else {
            panic!("expected a successful probe response");
        };
        assert!(expected.remove(&request_id));
    }
}

#[test]
fn whistle_verification_backlog_leaves_health_responsive() {
    assert_backlog_leaves_workspace_and_health_responsive(Command::GetWhistleStatus, 1);
}

#[test]
fn hosted_evaluations_leave_task_controls_responsive() {
    assert_backlog_leaves_workspace_and_health_responsive(
        Command::Evaluate {
            state: serde_json::Value::Null,
            questions: BTreeMap::new(),
            feature: None,
            timeout_secs: None,
        },
        EVALUATION_WORKERS,
    );
}

#[test]
fn usage_history_leaves_new_turns_and_health_responsive() {
    assert_backlog_leaves_workspace_and_health_responsive(
        Command::LoadUsageHistory {
            window: waku_protocol::usage_history::UsageWindow::TrailingDays(7),
            project_roots: Vec::new(),
        },
        USAGE_HISTORY_WORKERS,
    );
}

#[test]
fn deferred_admissions_keep_their_order_when_the_error_buffer_fills() {
    let (dispatcher, started, _release) = fixture();
    let mut connection = ConnectionDispatchState::default();
    let (outgoing, _replies) = unbounded();
    let session_id = Uuid::new_v4();
    let poll = Command::GetWhistleStatus;
    let evaluation = Command::Evaluate {
        state: serde_json::Value::Null,
        questions: BTreeMap::new(),
        feature: None,
        timeout_secs: None,
    };
    let mut submit = |command| {
        let request_id = Uuid::new_v4();
        assert!(dispatcher.dispatch_from_connection(
            Request {
                request_id,
                session_id,
                runtime_id: Uuid::nil(),
                command,
            },
            RequestReplies::detached(outgoing.clone()),
            0,
            None,
            &mut connection,
            128,
        ));
        request_id
    };

    for (command, workers, slots) in [
        (&poll, 1, WHISTLE_STATUS_QUEUE),
        (&evaluation, EVALUATION_WORKERS, EVALUATION_QUEUE),
    ] {
        for _ in 0..workers {
            submit(command.clone());
            started.recv_timeout(Duration::from_secs(1)).unwrap();
        }
        for _ in 0..slots {
            submit(command.clone());
        }
    }

    let first = submit(poll.clone());
    let expired = submit(evaluation);
    let second = submit(poll);
    assert_eq!(connection.pending.len(), 3);
    assert_eq!(connection.pending[1].request_id, expired);
    // Simulate expiry while visiting the second entry in a retry pass.
    connection.pending[1].deadline = Instant::now();
    for _ in 1..MAX_PENDING_ADMISSION_ERRORS {
        connection.responses.push_back(ServerMessage::Response {
            request_id: Uuid::new_v4(),
            outcome: ResponseOutcome::Ok {
                payload: ResponsePayload::Ack,
            },
        });
    }

    assert!(connection.retry_pending(&dispatcher, &dispatcher.hub, true));
    assert_eq!(connection.responses.len(), MAX_PENDING_ADMISSION_ERRORS);
    assert_eq!(
        connection
            .pending
            .iter()
            .map(|pending| pending.request_id)
            .collect::<Vec<_>>(),
        [first, second],
    );
}

fn assert_backlog_leaves_workspace_and_health_responsive(command: Command, workers: usize) {
    let (dispatcher, started, release) = fixture();
    let (outgoing, replies) = unbounded();
    let mut background: HashSet<_> = (0..HEAVY_REQUEST_WORKERS)
        .map(|_| dispatch(&dispatcher, command.clone(), &outgoing))
        .collect();
    for _ in 0..workers {
        started.recv_timeout(Duration::from_secs(1)).unwrap();
    }
    assert!(started.try_recv().is_err());

    let mut foreground = HashSet::from([
        dispatch(
            &dispatcher,
            Command::Workspace {
                operation: WorkspaceOperation::InspectCheckoutStatus {
                    cwd: "interactive-worktree".into(),
                    base: None,
                },
            },
            &outgoing,
        ),
        dispatch(&dispatcher, Command::GetSettings, &outgoing),
        dispatch(&dispatcher, Command::LoadTaskState, &outgoing),
        dispatch(
            &dispatcher,
            Command::Workspace {
                operation: WorkspaceOperation::CaptureTurnStart {
                    cwd: "interactive-worktree".into(),
                    session_id: Uuid::new_v4(),
                    turn_count: 1,
                    history_generation: None,
                },
            },
            &outgoing,
        ),
    ]);
    for _ in 0..foreground.len() {
        let ServerMessage::Response {
            request_id,
            outcome: ResponseOutcome::Ok { .. },
        } = replies.recv_timeout(Duration::from_secs(1)).unwrap()
        else {
            panic!("expected a successful foreground response");
        };
        assert!(foreground.remove(&request_id));
    }
    for _ in &background {
        release.send(()).unwrap();
    }
    for _ in 0..background.len() {
        let ServerMessage::Response {
            request_id,
            outcome: ResponseOutcome::Ok { .. },
        } = replies.recv_timeout(Duration::from_secs(1)).unwrap()
        else {
            panic!("expected a successful background response");
        };
        assert!(background.remove(&request_id));
    }
}

#[test]
fn slow_friends_and_sandbox_leave_controls_responsive() {
    let (dispatcher, started, release) = fixture();
    let (outgoing, replies) = unbounded();
    let commands = [
        Command::ProbeFriend {
            node_id: "controlled-peer".into(),
        },
        Command::SendFriendRequest {
            code: "controlled-peer".into(),
            name: "fixture".into(),
        },
        Command::SendFileToFriend {
            node_id: "controlled-peer".into(),
            path: "fixture".into(),
            title: None,
            note: None,
        },
        Command::SendMessageToFriend {
            node_id: "controlled-peer".into(),
            text: "fixture".into(),
        },
        Command::GetFriendSessions {
            node_id: "controlled-peer".into(),
            origin_url: "fixture".into(),
        },
        Command::WatchFriendSession {
            node_id: "controlled-peer".into(),
            origin_url: "fixture".into(),
            session_id: Uuid::new_v4(),
        },
        Command::SandboxSignIn {
            provider: ProviderKind::Codex,
        },
    ];
    let mut idle = Vec::new();
    for _ in 0..31 {
        let began = Instant::now();
        let id = dispatch(&dispatcher, Command::LoadTaskState, &outgoing);
        assert!(
            matches!(replies.recv_timeout(Duration::from_secs(1)).unwrap(), ServerMessage::Response { request_id, .. } if request_id == id)
        );
        idle.push(began.elapsed());
    }
    idle.remove(0);
    eprintln!(
        "queue-proof idle n=30 p95={:?} max={:?}",
        percentile(&mut idle, 95),
        idle.iter().max().unwrap()
    );
    let mut control_failures = Vec::new();
    let mut heavy_lane_failures = Vec::new();
    for command in commands {
        let label = pool_job_label(&command);
        let mut blocked = HashSet::new();
        for _ in 0..4 {
            blocked.insert(dispatch(&dispatcher, command.clone(), &outgoing));
        }
        for _ in 0..4 {
            started.recv_timeout(Duration::from_secs(2)).unwrap();
        }
        // Long control waits must leave the existing heavy lane available.
        let heavy_probe_id = dispatch(
            &dispatcher,
            Command::ProbeProvider {
                provider: ProviderKind::Codex,
                binary_override: None,
                discover_models: false,
                probe_version: false,
            },
            &outgoing,
        );
        blocked.insert(heavy_probe_id);
        let heavy_probe_started_while_blocked =
            started.recv_timeout(Duration::from_millis(250)).is_ok();
        eprintln!(
            "queue-proof {label}: unrelated heavy ProbeProvider started before release={heavy_probe_started_while_blocked}"
        );
        // Check separately isolated lanes while long requests remain blocked.
        for command in [
            Command::GetDaemonStats,
            Command::HydrateSession {
                session_id: Uuid::new_v4(),
            },
        ] {
            let id = dispatch(&dispatcher, command, &outgoing);
            assert!(
                matches!(replies.recv_timeout(Duration::from_secs(1)).unwrap(), ServerMessage::Response { request_id, .. } if request_id == id)
            );
        }
        let mut pending = HashMap::new();
        for _ in 0..30 {
            let began = Instant::now();
            let id = dispatch(&dispatcher, Command::LoadTaskState, &outgoing);
            pending.insert(id, began);
        }
        let deadline = Instant::now() + Duration::from_millis(900);
        let mut samples = Vec::new();
        while !pending.is_empty() {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let Ok(ServerMessage::Response {
                request_id,
                outcome,
            }) = replies.recv_timeout(remaining)
            else {
                break;
            };
            assert!(matches!(outcome, ResponseOutcome::Ok { .. }));
            samples.push(
                pending
                    .remove(&request_id)
                    .expect("only control probes complete before release")
                    .elapsed(),
            );
        }
        let responsive = pending.is_empty();
        eprintln!(
            "queue-proof {label}: {} / 30 controls completed before release",
            samples.len()
        );
        // Release before asserting so a baseline failure never strands work.
        for _ in 0..4 {
            release.send(()).unwrap();
        }
        release.send(()).unwrap();
        if !heavy_probe_started_while_blocked {
            started.recv_timeout(Duration::from_secs(1)).unwrap();
        }
        while !blocked.is_empty() || !pending.is_empty() {
            let ServerMessage::Response {
                request_id,
                outcome,
            } = replies.recv_timeout(Duration::from_secs(2)).unwrap()
            else {
                panic!("expected response")
            };
            assert!(matches!(outcome, ResponseOutcome::Ok { .. }));
            if let Some(began) = pending.remove(&request_id) {
                samples.push(began.elapsed());
            } else {
                assert!(
                    blocked.remove(&request_id),
                    "every accepted request completes exactly once"
                );
            }
        }
        let p95 = percentile(&mut samples, 95);
        let maximum = *samples.iter().max().unwrap();
        eprintln!("queue-proof {label} n=30 p95={p95:?} max={maximum:?}");
        if !(responsive
            && p95 <= Duration::from_millis(250)
            && maximum < Duration::from_secs(1))
        {
            control_failures.push(label.clone());
        }
        if !heavy_probe_started_while_blocked {
            heavy_lane_failures.push(label);
        }
    }
    assert!(
        control_failures.is_empty(),
        "slow operations blocked unrelated controls: {control_failures:?}"
    );
    assert!(
        heavy_lane_failures.is_empty(),
        "slow operations blocked unrelated heavy work: {heavy_lane_failures:?}"
    );
}
