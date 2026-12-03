use super::*;
use std::path::Path;

const RETRY_INTERVAL: Duration = Duration::from_millis(10);
const BUSY: &str = "daemon is busy preparing turn checkpoints; retry shortly";
const UNAVAILABLE: &str = "checkpoint admission is unavailable";

pub type CheckpointStartAction =
    Box<dyn FnOnce() -> anyhow::Result<ResponsePayload> + Send + 'static>;

/// A prepared checkpoint owns its canonical worktree identity and time budget.
/// Claiming is nonblocking. A successful action keeps the checkout claim alive
/// until the worker executes it or the action is dropped.
pub struct CheckpointStartWait {
    pub worktree: Arc<Path>,
    pub deadline: Instant,
    pub try_claim: Box<dyn FnMut() -> anyhow::Result<Option<CheckpointStartAction>> + Send>,
}

#[derive(Default)]
pub(super) struct CheckpointStartQueue {
    incoming: OnceLock<Option<Sender<PendingStart>>>,
}

struct PendingStart {
    request: Request,
    outgoing: RequestReplies,
    job: Option<PoolJob>,
    submission: PoolSubmission,
    action: Arc<Mutex<Option<CheckpointStartAction>>>,
    state: StartState,
    ready_since: Option<Instant>,
    _slot: DeferredAdmissionSlot,
}

enum StartState {
    Unprepared,
    Waiting(CheckpointStartWait),
    Ready,
}

impl CheckpointStartQueue {
    pub(super) fn submit(
        &self,
        dispatcher: &RequestDispatcher,
        request: Request,
        outgoing: RequestReplies,
        source_subscriber_id: u64,
        encoded_bytes: usize,
    ) -> Result<(), RpcError> {
        if !request.request_id.is_nil()
            && let Some(outcome) = dispatcher.hub.cached_response(request.request_id)
        {
            outgoing.send(ServerMessage::Response {
                request_id: request.request_id,
                outcome,
            });
            return Ok(());
        }

        let action = Arc::new(Mutex::new(None));
        let run = {
            let request = request.clone();
            let outgoing = outgoing.clone();
            let backend = dispatcher.backend.clone();
            let hub = dispatcher.hub.clone();
            let action = action.clone();
            Box::new(move || {
                let execution = action
                    .lock()
                    .take()
                    .map_or(RequestExecution::Normal, RequestExecution::CheckpointStart);
                let handled = handle_request_inner(
                    request,
                    outgoing,
                    source_subscriber_id,
                    None,
                    backend,
                    hub,
                    execution,
                );
                match handled.outcome {
                    ResponseOutcome::Ok { .. } => RequestTimingOutcome::Ok,
                    ResponseOutcome::Error { .. } => RequestTimingOutcome::Error,
                }
            })
        };
        let pool = &dispatcher.checkpoint_start_requests;
        let label = pool_job_label(&request.command);
        let mut job = PoolJob {
            label: label.clone(),
            run,
            submission: None,
            admitted: None,
        };
        let submission = pool.record_submission_start(&mut job);
        let Some(slot) = pool.reserve_deferred(encoded_bytes) else {
            pool.record_submission_result(
                &label,
                submission,
                Some(RequestTimingOutcome::AdmissionBusy),
            );
            return Err(RpcError::admission_busy(BUSY));
        };

        let incoming = self.incoming.get_or_init(|| {
            let (sender, receiver) = bounded(POOL_DEFERRED_ADMISSIONS_PER_POOL);
            let pool = pool.clone();
            let backend = dispatcher.backend.clone();
            let hub = dispatcher.hub.clone();
            std::thread::Builder::new()
                .name("goddard-checkpoint-admission".into())
                .spawn(move || run_queue(receiver, pool, backend, hub))
                .ok()
                .map(|_| sender)
        });
        let pending = PendingStart {
            request,
            outgoing,
            job: Some(job),
            submission,
            action,
            state: StartState::Unprepared,
            ready_since: None,
            _slot: slot,
        };
        // The shared deferred reservation also bounds this channel.
        if incoming
            .as_ref()
            .is_some_and(|sender| sender.try_send(pending).is_ok())
        {
            return Ok(());
        }
        pool.record_submission_result(
            &label,
            submission,
            Some(RequestTimingOutcome::WorkersUnavailable),
        );
        Err(RpcError::from(anyhow::anyhow!(UNAVAILABLE)))
    }
}

fn run_queue(
    incoming: Receiver<PendingStart>,
    pool: Arc<IndependentRequestPool>,
    backend: Arc<dyn Backend>,
    hub: Arc<Hub>,
) {
    let mut pending = VecDeque::<PendingStart>::new();
    let mut connected = true;
    let mut worktrees = HashSet::new();
    while connected || !pending.is_empty() {
        if pending.is_empty() {
            let Ok(job) = incoming.recv() else { break };
            pending.push_back(job);
        } else if connected {
            match incoming.recv_timeout(RETRY_INTERVAL) {
                Ok(job) => pending.push_back(job),
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => connected = false,
            }
        } else {
            std::thread::sleep(RETRY_INTERVAL);
        }
        pending.extend(incoming.try_iter());
        worktrees.clear();
        // Scan each queued request at most once per pass. A blocked checkout
        // cannot hold up the oldest request for a different worktree.
        for _ in 0..pending.len() {
            let mut job = pending
                .pop_front()
                .expect("the pass only visits queued jobs");
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                job.try_admit(&pool, &backend, &mut worktrees)
            })) {
                Ok(Ok(true)) => {}
                Ok(Ok(false)) => pending.push_back(job),
                Ok(Err((error, timing))) => job.reject(&pool, &hub, error, timing),
                Err(_) => job.reject(
                    &pool,
                    &hub,
                    RpcError::from(anyhow::anyhow!("checkpoint admission failed")),
                    RequestTimingOutcome::Panicked,
                ),
            }
        }
    }
}

type RejectedStart = (RpcError, RequestTimingOutcome);

impl PendingStart {
    fn try_admit(
        &mut self,
        pool: &IndependentRequestPool,
        backend: &Arc<dyn Backend>,
        worktrees: &mut HashSet<Arc<Path>>,
    ) -> Result<bool, RejectedStart> {
        let busy = || {
            (
                RpcError::admission_busy(BUSY),
                RequestTimingOutcome::AdmissionBusy,
            )
        };
        let failed = |error| (RpcError::from(error), RequestTimingOutcome::Error);
        if matches!(self.state, StartState::Unprepared) {
            if self.submission.started.elapsed() >= POOL_SUBMIT_WAIT {
                return Err(busy());
            }
            self.state = match backend.clone().prepare_checkpoint_start(&self.request) {
                Some(result) => StartState::Waiting(result.map_err(failed)?),
                None => StartState::Ready,
            };
        }
        let action = match &mut self.state {
            StartState::Waiting(wait) => {
                if Instant::now() >= wait.deadline {
                    return Err(failed(anyhow::anyhow!(
                        "turn checkpoint capture exceeded its 30-second time limit"
                    )));
                }
                if !worktrees.insert(wait.worktree.clone()) {
                    return Ok(false);
                }
                let Some(action) = (wait.try_claim)().map_err(failed)? else {
                    return Ok(false);
                };
                Some(action)
            }
            StartState::Ready => None,
            StartState::Unprepared => unreachable!(),
        };
        let ready_since = self.ready_since.get_or_insert_with(Instant::now);
        if ready_since.elapsed() >= POOL_SUBMIT_WAIT {
            return Err(busy());
        }
        *self.action.lock() = action;
        let job = self
            .job
            .take()
            .expect("pending checkpoint still owns its job");
        let label = job.label.clone();
        match pool.try_admit(job) {
            Ok(()) => {
                pool.record_submission_result(&label, self.submission, None);
                Ok(true)
            }
            Err(crossbeam_channel::TrySendError::Full(job)) => {
                self.job = Some(job);
                // Don't retain the worktree claim while waiting for worker capacity.
                self.action.lock().take();
                Ok(false)
            }
            Err(crossbeam_channel::TrySendError::Disconnected(job)) => {
                self.job = Some(job);
                self.action.lock().take();
                Err((
                    RpcError::from(anyhow::anyhow!(UNAVAILABLE)),
                    RequestTimingOutcome::WorkersUnavailable,
                ))
            }
        }
    }

    fn reject(
        self,
        pool: &IndependentRequestPool,
        hub: &Arc<Hub>,
        error: RpcError,
        outcome: RequestTimingOutcome,
    ) {
        if let Some(job) = self.job {
            pool.record_submission_result(&job.label, self.submission, Some(outcome));
        }
        if let Some(response) =
            dispatch_error_message(self.request.request_id, self.request.session_id, hub, error)
        {
            self.outgoing.send(response);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct WaitingCheckpoint(Arc<AtomicBool>);

    impl Backend for WaitingCheckpoint {
        fn prepare_checkpoint_start(
            self: Arc<Self>,
            request: &Request,
        ) -> Option<anyhow::Result<CheckpointStartWait>> {
            let Command::Workspace {
                operation: WorkspaceOperation::CaptureTurnStart { cwd, .. },
            } = &request.command
            else {
                return None;
            };
            let (worktree, waiting) = match cwd.to_str().unwrap() {
                "held" => ("same-worktree", true),
                "alias" => ("same-worktree", false),
                _ => ("another-worktree", false),
            };
            Some(Ok(CheckpointStartWait {
                worktree: Arc::from(Path::new(worktree)),
                deadline: Instant::now() + Duration::from_secs(30),
                try_claim: Box::new(move || {
                    if waiting && !self.0.load(Ordering::Acquire) {
                        return Ok(None);
                    }
                    Ok(Some(Box::new(|| Ok(ResponsePayload::Ack))))
                }),
            }))
        }

        fn handle(
            &self,
            _request: Request,
            _events: EventSink,
            _agent: Option<Uuid>,
        ) -> anyhow::Result<ResponsePayload> {
            panic!("a prepared checkpoint must execute its claim")
        }
    }

    #[test]
    fn checkpoint_waiters_preserve_worktree_order_and_bounded_admission() {
        let release = Arc::new(AtomicBool::new(false));
        let dispatcher = RequestDispatcher::new(
            Arc::new(WaitingCheckpoint(release.clone())),
            Arc::new(Hub::default()),
        );
        let (outgoing, replies) = unbounded();
        let submit = |cwd: &str| {
            let request_id = Uuid::new_v4();
            dispatcher.dispatch(
                Request {
                    request_id,
                    session_id: Uuid::nil(),
                    runtime_id: Uuid::nil(),
                    command: Command::Workspace {
                        operation: WorkspaceOperation::CaptureTurnStart {
                            cwd: cwd.into(),
                            session_id: Uuid::new_v4(),
                            turn_count: 1,
                            history_generation: None,
                        },
                    },
                },
                outgoing.clone(),
                0,
                None,
            );
            request_id
        };

        let mut waiting = HashSet::from([submit("held"), submit("alias")]);
        let independent = submit("independent");
        assert!(matches!(
            replies.recv_timeout(Duration::from_secs(3)).unwrap(),
            ServerMessage::Response { request_id, outcome: ResponseOutcome::Ok { .. } }
                if request_id == independent
        ));

        waiting.extend((waiting.len()..POOL_DEFERRED_ADMISSIONS_PER_POOL).map(|_| submit("held")));
        let overflow = submit("held");
        assert!(matches!(
            replies.recv_timeout(Duration::from_secs(3)).unwrap(),
            ServerMessage::Response { request_id, outcome: ResponseOutcome::Error { error } }
                if request_id == overflow && error.code == Some(waku_protocol::RpcErrorCode::AdmissionBusy)
        ));
        release.store(true, Ordering::Release);
        for _ in 0..waiting.len() {
            let ServerMessage::Response {
                request_id,
                outcome: ResponseOutcome::Ok { .. },
            } = replies.recv_timeout(Duration::from_secs(3)).unwrap()
            else {
                panic!("an admitted checkpoint should run after release");
            };
            assert!(waiting.remove(&request_id));
        }
    }
}
