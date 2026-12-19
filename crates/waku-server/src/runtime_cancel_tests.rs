//! Stop delivery and the ordering cut it makes in an occupied runtime mailbox.
use super::*;

struct HeldRuntime {
    runtime_id: Uuid,
    started: Sender<()>,
    release: Receiver<()>,
    stopped: Sender<Uuid>,
    signals: Sender<()>,
    prompts: Sender<String>,
    retire_after_operation: bool,
    settle_before_wait: bool,
    retired: AtomicBool,
}

impl HeldRuntime {
    fn run(
        &self,
        request: Request,
        cancellation: &RuntimeCancellation,
    ) -> anyhow::Result<ResponsePayload> {
        if matches!(
            &request.command,
            Command::Rollback { .. } | Command::Prompt { .. } | Command::Cancel
        ) {
            anyhow::ensure!(request.runtime_id == self.runtime_id, "stale runtime");
        }
        if matches!(&request.command, Command::Cancel) && self.retired.load(Ordering::Acquire) {
            anyhow::ensure!(
                cancellation.signalled_operation_settled(),
                "the runtime retired without a completion receipt for this Stop"
            );
        }
        if matches!(
            &request.command,
            Command::Rollback { .. } | Command::Prompt { .. }
        ) {
            let signals = self.signals.clone();
            cancellation.bind_runtime(request.runtime_id, move || {
                let _ = signals.send(());
            });
        }
        match request.command {
            Command::Rollback { .. } => {
                if self.retire_after_operation && self.settle_before_wait {
                    self.retired.store(true, Ordering::Release);
                    cancellation.settle_operation();
                }
                self.started.send(())?;
                self.release.recv()?;
                if self.retire_after_operation && !self.settle_before_wait {
                    self.retired.store(true, Ordering::Release);
                    cancellation.settle_operation();
                }
            }
            Command::Cancel => {
                self.signals.send(())?;
                self.stopped.send(request.request_id)?;
            }
            Command::Prompt { prompt, .. } => {
                if prompt == "preparing prompt" {
                    self.started.send(())?;
                    self.release.recv()?;
                }
                cancellation.deliver(|| {
                    self.prompts.send(prompt)?;
                    Ok(())
                })?;
            }
            _ => {}
        }
        Ok(ResponsePayload::Ack)
    }
}

impl Backend for HeldRuntime {
    fn handle(
        &self,
        request: Request,
        _: EventSink,
        _: Option<Uuid>,
    ) -> anyhow::Result<ResponsePayload> {
        self.run(request, &RuntimeCancellation::default())
    }

    fn handle_with_cancellation(
        &self,
        request: Request,
        _: EventSink,
        _: Option<Uuid>,
        cancellation: &RuntimeCancellation,
    ) -> anyhow::Result<ResponsePayload> {
        self.run(request, cancellation)
    }
}

struct Fixture {
    dispatcher: Arc<RequestDispatcher>,
    started: Receiver<()>,
    release: Sender<()>,
    stopped: Receiver<Uuid>,
    signals: Receiver<()>,
    prompts: Receiver<String>,
    outgoing: Sender<ServerMessage>,
    replies: Receiver<ServerMessage>,
    session: Uuid,
    runtime: Uuid,
}

impl Fixture {
    fn new() -> Self {
        Self::with_retirement(false, false)
    }

    fn with_retirement(retire_after_operation: bool, settle_before_wait: bool) -> Self {
        let (started, started_rx) = unbounded();
        let (release, release_rx) = unbounded();
        let (stopped, stopped_rx) = unbounded();
        let (signals, signals_rx) = unbounded();
        let (prompts, prompt_rx) = unbounded();
        let (outgoing, replies) = unbounded();
        let runtime = Uuid::new_v4();
        Self {
            dispatcher: Arc::new(RequestDispatcher::new(
                Arc::new(HeldRuntime {
                    runtime_id: runtime,
                    started,
                    release: release_rx,
                    stopped,
                    signals,
                    prompts,
                    retire_after_operation,
                    settle_before_wait,
                    retired: AtomicBool::new(false),
                }),
                Arc::new(Hub::default()),
            )),
            started: started_rx,
            release,
            stopped: stopped_rx,
            signals: signals_rx,
            prompts: prompt_rx,
            outgoing,
            replies,
            session: Uuid::new_v4(),
            runtime,
        }
    }

    fn send(&self, command: Command) -> Uuid {
        let request_id = Uuid::new_v4();
        self.send_as(command, self.runtime, request_id, None);
        request_id
    }

    fn send_as(&self, command: Command, runtime_id: Uuid, request_id: Uuid, agent: Option<Uuid>) {
        self.dispatcher.dispatch(
            Request {
                request_id,
                session_id: self.session,
                runtime_id,
                command,
            },
            self.outgoing.clone(),
            0,
            agent,
        );
    }

    fn replies(&self, count: usize) -> HashMap<Uuid, ResponseOutcome> {
        (0..count)
            .map(
                |_| match self.replies.recv_timeout(Duration::from_secs(5)).unwrap() {
                    ServerMessage::Response {
                        request_id,
                        outcome,
                    } => (request_id, outcome),
                    _ => panic!("expected a correlated reply"),
                },
            )
            .collect()
    }
}

#[test]
fn only_the_stop_that_signalled_an_operation_can_use_its_retirement_receipt() {
    for settled_before_stop in [false, true] {
        let fixture = Fixture::with_retirement(true, settled_before_stop);
        fixture.send(Command::Rollback { turns: 1 });
        fixture
            .started
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        let stop = fixture.send(Command::Cancel);
        fixture
            .signals
            .recv_timeout(Duration::from_millis(250))
            .unwrap();
        let stale = Uuid::new_v4();
        fixture.send_as(Command::Cancel, Uuid::new_v4(), stale, None);
        fixture.release.send(()).unwrap();
        let replies = fixture.replies(3);
        assert!(matches!(replies[&stop], ResponseOutcome::Ok { .. }));
        assert!(matches!(replies[&stale], ResponseOutcome::Error { .. }));

        // A new Stop after retirement did not signal that operation. Replaying
        // the completed Stop keeps its cached reply and does not execute it again.
        let late = fixture.send(Command::Cancel);
        fixture.send_as(Command::Cancel, fixture.runtime, stop, None);
        let replies = fixture.replies(2);
        assert!(matches!(replies[&late], ResponseOutcome::Error { .. }));
        assert!(matches!(replies[&stop], ResponseOutcome::Ok { .. }));
        assert_eq!(fixture.stopped.try_iter().collect::<Vec<_>>(), [stop]);
        assert_eq!(
            fixture.signals.try_iter().count(),
            1,
            "a replay signalled again"
        );
    }
}

fn prompt(text: &str) -> Command {
    Command::Prompt {
        prompt: text.into(),
        runtime_mode: None,
        turn_id: None,
        message_id: None,
        hidden: false,
        attachments: Vec::new(),
    }
}

#[test]
fn held_runtime_rejects_excess_prompts_and_keeps_stop_reachable() {
    // Hold a real mailbox at the backend boundary while a client submits
    // prompts faster than that runtime can execute them.
    const SUBMISSIONS: usize = 512;
    let fixture = Fixture::new();
    let active = fixture.send(Command::Rollback { turns: 1 });
    fixture.started.recv_timeout(Duration::from_secs(2)).unwrap();
    let body = "a".repeat(64 * 1024);
    let requests: Vec<_> = (0..SUBMISSIONS)
        .map(|i| {
            let text = format!("{i}:{body}");
            (fixture.send(prompt(&text)), text)
        })
        .collect();
    let pending = fixture.dispatcher.runtime_mailboxes.lock()[&fixture.session]
        .sender
        .len();
    let rejections: HashSet<_> = fixture
        .replies
        .try_iter()
        .map(|reply| match reply {
            ServerMessage::Response {
                request_id,
                outcome: ResponseOutcome::Error { error },
            } if error.code == Some(waku_protocol::RpcErrorCode::AdmissionBusy) => request_id,
            other => panic!("unexpected overload reply: {other:?}"),
        })
        .collect();
    eprintln!(
        "held mailbox retained {pending} prompts (~{} MiB) and rejected {} before release",
        pending * body.len() / (1024 * 1024),
        rejections.len()
    );
    assert_eq!(pending, RUNTIME_REQUEST_QUEUE);
    let hub = fixture.dispatcher.hub.clone();
    hub.begin_runtime(fixture.session, fixture.runtime);
    let (mut other, _, other_thread) =
        super::queue_admission_tests::connect(fixture.dispatcher.clone(), hub.clone());
    let (mut legacy, legacy_shutdown, legacy_thread) =
        super::queue_admission_tests::connect(fixture.dispatcher.clone(), hub.clone());
    write_json(
        &mut legacy,
        &ClientMessage::Request(Request {
            request_id: Uuid::nil(),
            session_id: fixture.session,
            runtime_id: fixture.runtime,
            command: prompt("legacy overflow"),
        }),
    )
    .unwrap();
    let message = legacy.read().unwrap().into_text().unwrap();
    assert!(matches!(
        serde_json::from_str::<ServerMessage>(&message).unwrap(),
        ServerMessage::Event(event) if event.event.kind == "localizedNotice"
            && event.event.payload["message"] == RUNTIME_ADMISSION_FULL
    ));

    let health = Uuid::new_v4();
    write_json(
        &mut other,
        &ClientMessage::Request(Request {
            request_id: health,
            session_id: Uuid::nil(),
            runtime_id: Uuid::nil(),
            command: Command::GetSettings,
        }),
    )
    .unwrap();
    let (id, outcome) = super::queue_admission_tests::read(&mut other);
    assert_eq!(id, health);
    assert!(matches!(outcome, ResponseOutcome::Ok { .. }));
    // Without an active runtime stream for the notification, send the retry
    // close reason on that connection instead of reporting success.
    write_json(
        &mut other,
        &ClientMessage::Request(Request {
            request_id: Uuid::nil(),
            session_id: fixture.session,
            runtime_id: Uuid::new_v4(),
            command: prompt("obsolete notification"),
        }),
    )
    .unwrap();
    assert!(matches!(
        other.read().unwrap(),
        Message::Close(Some(frame)) if frame.code == CloseCode::Again
    ));
    other_thread.join().unwrap();

    let stop = Uuid::new_v4();
    write_json(
        &mut legacy,
        &ClientMessage::Request(Request {
            request_id: stop,
            session_id: fixture.session,
            runtime_id: fixture.runtime,
            command: Command::Cancel,
        }),
    )
    .unwrap();
    fixture
        .signals
        .recv_timeout(Duration::from_millis(250))
        .unwrap();
    fixture.release.send(()).unwrap();
    assert_eq!(pending + rejections.len(), SUBMISSIONS);
    let completed = fixture.replies(pending + 1);
    let (id, outcome) = super::queue_admission_tests::read(&mut legacy);
    assert_eq!(id, stop);
    assert!(matches!(outcome, ResponseOutcome::Ok { .. }));
    drop(legacy);
    legacy_shutdown.store(true, Ordering::Release);
    legacy_thread.join().unwrap();
    assert!(matches!(completed[&active], ResponseOutcome::Ok { .. }));
    assert_eq!(fixture.stopped.try_iter().collect::<Vec<_>>(), [stop]);
    let expected: Vec<_> = requests
        .into_iter()
        .filter_map(|(id, text)| {
            if rejections.contains(&id) {
                assert!(!completed.contains_key(&id));
                None
            } else {
                assert!(matches!(completed[&id], ResponseOutcome::Ok { .. }));
                Some(text)
            }
        })
        .collect();
    assert_eq!(fixture.prompts.try_iter().collect::<Vec<_>>(), expected);
    let after = fixture.send(prompt("after recovery"));
    assert!(matches!(fixture.replies(1)[&after], ResponseOutcome::Ok { .. }));
    assert_eq!(fixture.prompts.try_recv().unwrap(), "after recovery");
}

#[test]
fn runtime_mailboxes_enforce_per_session_and_shared_byte_budgets() {
    let fixture = Fixture::new();
    let enqueue = |session_id, command, encoded_bytes| {
        let request_id = Uuid::new_v4();
        assert!(fixture.dispatcher.dispatch_inner(
            Request {
                request_id,
                session_id,
                runtime_id: fixture.runtime,
                command,
            },
            RequestReplies::detached(fixture.outgoing.clone()),
            0,
            None,
            None,
            encoded_bytes,
        ));
        request_id
    };
    let mut accepted = HashSet::new();
    for _ in 0..RUNTIME_TOTAL_QUEUED_BYTES / RUNTIME_MAILBOX_BYTES {
        let session = Uuid::new_v4();
        accepted.insert(enqueue(session, Command::Rollback { turns: 1 }, 0));
        fixture.started.recv_timeout(Duration::from_secs(2)).unwrap();
        accepted.insert(enqueue(session, prompt("accepted"), RUNTIME_MAILBOX_BYTES));
        let busy = enqueue(session, prompt("over per-session byte budget"), 1);
        assert!(matches!(
            &fixture.replies(1)[&busy],
            ResponseOutcome::Error { error }
                if error.code == Some(waku_protocol::RpcErrorCode::AdmissionBusy)
        ));
    }
    let new_session = Uuid::new_v4();
    let busy = enqueue(new_session, prompt("over shared byte budget"), 1);
    assert!(matches!(
        &fixture.replies(1)[&busy],
        ResponseOutcome::Error { error }
            if error.code == Some(waku_protocol::RpcErrorCode::AdmissionBusy)
    ));
    assert!(!fixture.dispatcher.runtime_mailboxes.lock().contains_key(&new_session));
    for _ in 0..RUNTIME_TOTAL_QUEUED_BYTES / RUNTIME_MAILBOX_BYTES {
        fixture.release.send(()).unwrap();
    }
    let completed = fixture.replies(accepted.len());
    assert!(accepted.iter().all(|id| matches!(completed[id], ResponseOutcome::Ok { .. })));
    let recovered = enqueue(new_session, prompt("after recovery"), RUNTIME_MAILBOX_BYTES);
    assert!(matches!(fixture.replies(1)[&recovered], ResponseOutcome::Ok { .. }));
}

#[test]
fn stop_signals_the_running_operation_without_waiting_for_its_mailbox() {
    let fixture = Fixture::new();
    fixture.send(Command::Rollback { turns: 1 });
    fixture
        .started
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    let began = Instant::now();
    let expected: HashSet<_> = (0..30).map(|_| fixture.send(Command::Cancel)).collect();
    let deadline = began + Duration::from_millis(250);
    let mut signals = Vec::new();
    while signals.len() < 30 {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        let Ok(()) = fixture.signals.recv_timeout(remaining) else {
            break;
        };
        signals.push(began.elapsed());
    }
    let delivered_before_release = signals.len();
    fixture.release.send(()).unwrap();
    let replies = fixture.replies(31);
    assert_eq!(fixture.stopped.try_iter().collect::<HashSet<_>>(), expected);
    assert_eq!(replies.len(), 31, "each accepted request replies once");
    assert!(
        replies
            .values()
            .all(|outcome| matches!(outcome, ResponseOutcome::Ok { .. }))
    );
    assert_eq!(
        delivered_before_release, 30,
        "Stop waited behind the operation it should interrupt"
    );
}

#[test]
fn stop_prevents_an_active_prompt_preparation_from_starting_a_turn_after_stop() {
    let fixture = Fixture::new();
    let active = fixture.send(prompt("preparing prompt"));
    fixture
        .started
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    fixture.send(Command::Cancel);
    let later = fixture.send(prompt("sent after Stop"));
    fixture.release.send(()).unwrap();
    let replies = fixture.replies(3);
    let executed: Vec<_> = fixture.prompts.try_iter().collect();
    assert!(
        matches!(replies[&active], ResponseOutcome::Error { .. }),
        "a stopped active preparation must not start a turn after Stop"
    );
    assert!(matches!(replies[&later], ResponseOutcome::Ok { .. }));
    assert_eq!(executed, ["sent after Stop"]);
}

#[test]
fn scoped_and_stale_stop_requests_cannot_signal_the_bound_driver() {
    for scoped in [false, true] {
        let fixture = Fixture::new();
        fixture.send(Command::Rollback { turns: 1 });
        fixture
            .started
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        let id = Uuid::new_v4();
        fixture.send_as(
            Command::Cancel,
            if scoped {
                fixture.runtime
            } else {
                Uuid::new_v4()
            },
            id,
            scoped.then(Uuid::new_v4),
        );
        let signaled = fixture.signals.try_recv().is_ok();
        fixture.release.send(()).unwrap();
        let replies = fixture.replies(2);
        assert!(
            !signaled,
            "an unauthorized or stale Stop reached the driver"
        );
        assert!(matches!(replies[&id], ResponseOutcome::Error { .. }));
        assert!(fixture.signals.is_empty());
        assert!(fixture.stopped.is_empty());
    }
}

#[test]
fn replaying_a_completed_stop_does_not_interrupt_a_later_operation() {
    let fixture = Fixture::new();
    let original = fixture.send(Command::Cancel);
    fixture.replies(1);
    assert_eq!(
        fixture
            .stopped
            .recv_timeout(Duration::from_secs(1))
            .unwrap(),
        original
    );
    fixture.signals.try_iter().for_each(drop);
    fixture.send(Command::Rollback { turns: 1 });
    fixture
        .started
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    fixture.send_as(Command::Cancel, fixture.runtime, original, None);
    let signaled = fixture.signals.try_recv().is_ok();
    fixture.release.send(()).unwrap();
    let replies = fixture.replies(2);
    assert!(!signaled);
    assert!(matches!(replies[&original], ResponseOutcome::Ok { .. }));
    assert!(fixture.signals.is_empty());
    assert!(fixture.stopped.is_empty(), "cached Stop executed again");
}

#[test]
fn stop_preserves_queued_user_prompt_order() {
    let fixture = Fixture::new();
    fixture.send(Command::Rollback { turns: 1 });
    fixture
        .started
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    fixture.send(prompt("earlier accepted prompt"));
    fixture.send(Command::Cancel);
    fixture.send(prompt("later prompt"));
    fixture.release.send(()).unwrap();
    let replies = fixture.replies(4);
    assert!(
        replies
            .values()
            .all(|reply| matches!(reply, ResponseOutcome::Ok { .. }))
    );
    assert_eq!(
        fixture.prompts.try_iter().collect::<Vec<_>>(),
        ["earlier accepted prompt", "later prompt"]
    );
}

#[test]
fn stop_and_final_prompt_enqueue_have_one_order() {
    let cancellation = RuntimeCancellation::default();
    let runtime = Uuid::new_v4();
    let (wire, received) = unbounded();
    let interrupt = wire.clone();
    cancellation.bind_runtime(runtime, move || {
        interrupt.send("stop").unwrap();
    });
    let (started, starting) = unbounded();
    std::thread::scope(|scope| {
        cancellation
            .deliver(|| {
                scope.spawn(|| {
                    started.send(()).unwrap();
                    cancellation.signal(runtime);
                });
                starting.recv_timeout(Duration::from_secs(5)).unwrap();
                // Stop has started, but the final enqueue owns the gate.
                wire.send("prompt")?;
                Ok(())
            })
            .unwrap();
    });
    assert_eq!(received.try_iter().collect::<Vec<_>>(), ["prompt", "stop"]);
    assert!(
        cancellation
            .deliver(|| {
                wire.send("late prompt")?;
                Ok(())
            })
            .is_err()
    );
    assert!(received.try_recv().is_err());
}

#[test]
fn checked_recovery_cancel_does_not_preempt_before_turn_validation() {
    let fixture = Fixture::new();
    fixture.send(Command::Rollback { turns: 1 });
    fixture
        .started
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    let checked = fixture.send(Command::CancelRecoveryTurn {
        turn_id: Uuid::new_v4(),
        history_generation: 0,
        metadata_revision: 0,
    });
    assert!(
        fixture
            .signals
            .recv_timeout(Duration::from_millis(250))
            .is_err()
    );
    fixture.release.send(()).unwrap();
    let replies = fixture.replies(2);
    assert!(matches!(replies[&checked], ResponseOutcome::Ok { .. }));
    assert!(fixture.signals.try_recv().is_err());
}
