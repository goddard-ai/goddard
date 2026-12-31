use crate::sinks::*;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io;
use std::io::Write as _;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, bail};
use base64::Engine as _;
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use parking_lot::Mutex;
use subtle::ConstantTimeEq as _;
use tungstenite::handshake::server::{
    ErrorResponse, Request as HandshakeRequest, Response as HandshakeResponse,
};
use tungstenite::http::{StatusCode, header::ORIGIN};
use tungstenite::protocol::{CloseFrame, WebSocketConfig, frame::coding::CloseCode};
use tungstenite::{Message, WebSocket, accept_hdr_with_config};
use uuid::Uuid;
use waku_base::request_timing::PhaseCapture;

use waku_protocol::event_to_wire;
use waku_protocol::resources::ResourceOperation;
use waku_protocol::workspace::WorkspaceOperation;

use waku_protocol::MAX_WIRE_MESSAGE_BYTES;
use waku_protocol::model::{AgentSession, DriverEvent, Project, ProviderKind, SessionStatus};
use waku_protocol::{
    ClientMessage, Command, DaemonExposure, PROTOCOL_VERSION, ReplayCursor, Request,
    RequestTimingOutcome, RequestTimingSample, ResponseOutcome, ResponsePayload, RpcError,
    SequencedEvent, ServerMessage, WireDriverEvent,
};

#[path = "checkpoint_admission.rs"]
mod checkpoint_admission;
use checkpoint_admission::CheckpointQueue;
pub use checkpoint_admission::{CheckpointAction, CheckpointWait};

const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(25);
static PARKED_LANDINGS: AtomicUsize = AtomicUsize::new(0);
struct ParkedLanding;
impl Drop for ParkedLanding {
    fn drop(&mut self) {
        PARKED_LANDINGS.fetch_sub(1, Ordering::AcqRel);
    }
}
const SOCKET_POLL_INTERVAL: Duration = Duration::from_millis(25);
// Yield to inbound clicks even when producers keep the outbound FIFO full.
const BUSY_SOCKET_POLL_INTERVAL: Duration = Duration::from_millis(1);
const QUICK_REPLY_POLL_WINDOW: Duration = Duration::from_millis(5);
const SOCKET_WRITE_BATCH: usize = 32;
const SOCKET_WRITE_BUDGET: Duration = Duration::from_millis(2);
const NAVIGATION_REPLY_BURST: usize = 8;
const DESCRIPTOR_RECOVERY_INTERVAL: Duration = Duration::from_millis(250);
const DESCRIPTOR_WARNING_INTERVAL: Duration = Duration::from_secs(30);
/// A socket write that makes no progress for this long means the client is
/// not reading. Keeping the connection would let its event queue grow without
/// bound, so it is dropped; clients reconnect and resume from their cursors.
const SOCKET_WRITE_STALL_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_HANDSHAKE_MESSAGE_BYTES: usize = 64 * 1024;
/// Webhook sniffing needs only the request line — a `POST` plus the trigger
/// path is well under a kilobyte; anything longer falls through to the
/// WebSocket handshake to reject.
const MAX_REQUEST_LINE_BYTES: usize = 1024;
const MAX_CONNECTIONS: usize = 64;
// Reserve one of the four heavy workers for file-tree reads. Expanded trees
// can be slow in their own right, so they do not share task-opening capacity.
const HEAVY_REQUEST_WORKERS: usize = 3;
const HEAVY_REQUEST_QUEUE: usize = 24;
const FILE_TREE_REQUEST_WORKERS: usize = 1;
const FILE_TREE_REQUEST_QUEUE: usize = 8;
const PROJECT_FILE_INDEX_WORKERS: usize = 2;
const PROJECT_FILE_INDEX_QUEUE: usize = 16;
const ARCHIVE_SNAPSHOT_WORKERS: usize = 2;
const ARCHIVE_SNAPSHOT_QUEUE: usize = 24;
const ARCHIVE_PREVIEW_WORKERS: usize = 2;
const ARCHIVE_PREVIEW_QUEUE: usize = 8;
const USAGE_HISTORY_WORKERS: usize = 2;
const USAGE_HISTORY_QUEUE: usize = 8;
const WORKTREE_REMOVAL_WORKERS: usize = 2;
const WORKTREE_REMOVAL_QUEUE: usize = 16;
const TURN_CHECKPOINT_WORKERS: usize = 2;
const NOTIFICATION_POLL_WORKERS: usize = 2;
const NOTIFICATION_POLL_QUEUE: usize = 8;
const PULL_REQUEST_LOOKUP_WORKERS: usize = 2;
const PULL_REQUEST_LOOKUP_QUEUE: usize = 16;
const UPSTREAM_FETCH_WORKERS: usize = 2;
const UPSTREAM_FETCH_QUEUE: usize = 16;
const PROVIDER_USAGE_WORKERS: usize = 2;
const PROVIDER_USAGE_QUEUE: usize = 12;
const PROVIDER_PROBE_WORKERS: usize = 2;
const PROVIDER_PROBE_QUEUE: usize = 12;
const PROVIDER_VERSION_WORKERS: usize = 2;
const PROVIDER_VERSION_QUEUE: usize = 12;
const PROVIDER_HISTORY_WORKERS: usize = 2;
const PROVIDER_HISTORY_QUEUE: usize = 16;
const SLASH_CATALOG_WORKERS: usize = 2;
const SLASH_CATALOG_QUEUE: usize = 12;
const EVALUATION_WORKERS: usize = 2;
const EVALUATION_QUEUE: usize = 16;
const RESOURCE_REQUEST_WORKERS: usize = 2;
const RESOURCE_REQUEST_QUEUE: usize = 24;
const RESOURCE_INVENTORY_QUEUE: usize = 24;
const RESOURCE_CLEANUP_REQUEST_QUEUE: usize = 24;
/// A request may wait this long for bounded pool capacity before receiving a
/// busy response. While it waits, its connection keeps reading other requests.
const POOL_SUBMIT_WAIT: Duration = Duration::from_secs(5);
// Shared per-pool budget sized to the connection limit. One connection may
// use the budget, preserving bursts without unbounded deferred requests.
const POOL_DEFERRED_ADMISSIONS_PER_POOL: usize = MAX_CONNECTIONS;
const POOL_DEFERRED_BYTES_PER_POOL: usize = MAX_WIRE_MESSAGE_BYTES;
const MAX_PENDING_ADMISSION_ERRORS: usize = 80;
const CONTROL_REQUEST_WORKERS: usize = 3;
const CONTROL_REQUEST_QUEUE: usize = 64;
const TASK_SAVE_REQUEST_QUEUE: usize = 64;
const LONG_CONTROL_REQUEST_WORKERS: usize = 4;
const LONG_CONTROL_REQUEST_QUEUE: usize = 64;
const HEALTH_REQUEST_WORKERS: usize = 2;
const HEALTH_REQUEST_QUEUE: usize = 16;
const WHISTLE_STATUS_QUEUE: usize = 16;
const NAVIGATION_REQUEST_WORKERS: usize = 2;
const NAVIGATION_REQUEST_QUEUE: usize = 64;
const LANDING_CONTROL_WORKERS: usize = 2;
const LANDING_CONTROL_QUEUE: usize = 64;
const RUNTIME_REQUEST_QUEUE: usize = 256;
// Keep room for Stop and end-of-lifecycle commands on the same FIFO.
const RUNTIME_CONTROL_RESERVE: usize = 32;
const RUNTIME_MAILBOX_BYTES: usize = MAX_WIRE_MESSAGE_BYTES;
const RUNTIME_TOTAL_QUEUED_BYTES: usize = 4 * MAX_WIRE_MESSAGE_BYTES;
const RUNTIME_ADMISSION_FULL: &str = "The runtime request queue is full. Try again shortly.";
/// A pooled request job. The label is the command's wire `type` tag —
/// Workspace and resource jobs add their operation tag — so a
/// full or slow pool names what it holds instead of just counting it.
struct PoolJob {
    label: String,
    run: Box<dyn FnOnce() -> RequestTimingOutcome + Send + 'static>,
    submission: Option<PoolSubmission>,
    admitted: Option<Instant>,
}

#[derive(Clone, Copy)]
struct PoolSubmission {
    sequence: u64,
    started: Instant,
}

const SLOW_REQUEST: Duration = Duration::from_millis(250);
const RECENT_SLOW_LIMIT: usize = 16;

fn timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// A job holding a worker this long earns a stderr line — the subprocess
/// gate's `OUTLIER_HOLD` convention. The sample's `running_ms` records
/// that it happened; stderr records when.
const OUTLIER_JOB_RUN: Duration = Duration::from_secs(60);

/// Per-command pool counters, keyed by [`pool_job_label`]. `queued` is a
/// live gauge maintained at submit and pickup time; the rest accumulate.
#[derive(Default)]
struct CommandStats {
    submits: u64,
    queued: u32,
    completed: u64,
    queue_ms: u64,
    max_queue_ms: u64,
    run_ms: u64,
    max_run_ms: u64,
    rejected: u64,
}

/// A job occupying a worker thread right now. `outlier_logged` keeps the
/// once-per-job stderr line single even though the stats sampler observes
/// the same job for many minutes.
struct RunningJob {
    worker: String,
    label: String,
    started: Instant,
    sequence: u64,
    admission_ms: u64,
    queue_ms: u64,
    phases: PhaseCapture,
    outlier_logged: bool,
}

#[derive(Default)]
struct RequestPoolStats {
    workers: u32,
    submits: u64,
    waited: u64,
    wait_ms: u64,
    max_wait_ms: u64,
    rejected: u64,
    deferred: usize,
    commands: HashMap<String, CommandStats>,
    waiting: BTreeMap<u64, Instant>,
    recent_slow: VecDeque<RequestTimingSample>,
    /// One row per worker's current job — a queue pinned at capacity is
    /// only diagnosable if the busy workers are named too.
    running: Vec<RunningJob>,
}

impl RequestPoolStats {
    fn command(&mut self, label: &str) -> &mut CommandStats {
        self.commands.entry(label.to_owned()).or_default()
    }

    fn record_slow(&mut self, sample: RequestTimingSample) {
        if self.recent_slow.len() == RECENT_SLOW_LIMIT {
            self.recent_slow.pop_front();
        }
        self.recent_slow.push_back(sample);
    }
}

/// Retain the most recent statistics for each lane without keeping its queue
/// open after the dispatcher shuts down.
#[derive(Clone)]
struct RequestPoolTelemetry {
    stats: Arc<Mutex<RequestPoolStats>>,
    jobs: Weak<Sender<PoolJob>>,
    queue_capacity: u32,
}

static REQUEST_POOLS: OnceLock<Mutex<HashMap<&'static str, RequestPoolTelemetry>>> = OnceLock::new();

fn request_pools() -> &'static Mutex<HashMap<&'static str, RequestPoolTelemetry>> {
    REQUEST_POOLS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Pool counters for daemon diagnostics: totals accumulate since boot, while
/// `queued` and each command's `running`/`running_ms` read live at call
/// time — the fields that name a pinned queue's jobs.
pub fn request_pool_snapshot() -> BTreeMap<String, waku_protocol::RequestPoolSample> {
    let pools = request_pools().lock().clone();
    let at_ms = timestamp_ms();
    let mut warnings = Vec::new();
    let snapshot = pools
        .into_iter()
        .map(|(name, telemetry)| {
            let mut stats = telemetry.stats.lock();
            let queued = telemetry.jobs.upgrade().map_or_else(
                // After the last sender drops, workers may still be draining
                // accepted jobs. No new submissions can enter this pool.
                || stats.waiting.len().saturating_sub(stats.deferred),
                |jobs| jobs.len(),
            );
            let mut commands: BTreeMap<String, waku_protocol::RequestCommandSample> = stats
                .commands
                .iter()
                .map(|(label, command)| {
                    (
                        label.clone(),
                        waku_protocol::RequestCommandSample {
                            submits: command.submits,
                            queued: command.queued,
                            running: 0,
                            running_ms: 0,
                            completed: command.completed,
                            queue_ms: command.queue_ms,
                            max_queue_ms: command.max_queue_ms,
                            run_ms: command.run_ms,
                            max_run_ms: command.max_run_ms,
                            rejected: command.rejected,
                        },
                    )
                })
                .collect();
            let mut active = Vec::with_capacity(stats.running.len());
            for running in &mut stats.running {
                let running_ms = running.started.elapsed().as_millis() as u64;
                if running_ms >= OUTLIER_JOB_RUN.as_millis() as u64 && !running.outlier_logged {
                    warnings.push((name, running.label.clone(), running_ms));
                    running.outlier_logged = true;
                }
                let command = commands.entry(running.label.clone()).or_default();
                command.running += 1;
                command.running_ms = command.running_ms.max(running_ms);
                let phase = running.phases.active();
                active.push(RequestTimingSample {
                    sequence: running.sequence,
                    operation: running.label.clone(),
                    at_ms,
                    admission_ms: running.admission_ms,
                    queue_ms: running.queue_ms,
                    worker_ms: running_ms,
                    phase: phase.map(|(name, _)| name.to_owned()),
                    phase_ms: phase.map(|(_, ms)| ms),
                    completed_phases_ms: BTreeMap::new(),
                    outcome: None,
                });
            }
            (
                name.to_owned(),
                waku_protocol::RequestPoolSample {
                    workers: stats.workers,
                    queue_capacity: telemetry.queue_capacity,
                    oldest_waiting_ms: stats
                        .waiting
                        .first_key_value()
                        .map_or(0, |(_, started)| started.elapsed().as_millis() as u64),
                    submits: stats.submits,
                    queued: queued.saturating_add(stats.deferred) as u32,
                    waited: stats.waited,
                    wait_ms: stats.wait_ms,
                    max_wait_ms: stats.max_wait_ms,
                    rejected: stats.rejected,
                    commands,
                    active,
                    recent_slow: stats.recent_slow.iter().cloned().collect(),
                },
            )
        })
        .collect();
    for (pool, label, running_ms) in warnings {
        eprintln!("goddard-daemon: {pool} request `{label}` has held a worker for {running_ms}ms");
    }
    snapshot
}

/// Fixed execution, queue, and deferred-admission bounds for daemon requests.
struct IndependentRequestPool {
    name: &'static str,
    jobs: Arc<Sender<PoolJob>>,
    stats: Arc<Mutex<RequestPoolStats>>,
    lazy_workers: Option<LazyRequestWorkers>,
    deferred_count: Arc<AtomicUsize>,
    deferred_bytes: Arc<AtomicUsize>,
}

struct LazyRequestWorkers {
    receiver: Mutex<Option<Receiver<PoolJob>>>,
    count: usize,
    started: OnceLock<()>,
}

fn next_task_save(
    saves: &Receiver<PoolJob>,
    registrations: &Receiver<PoolJob>,
    last_was_registration: bool,
) -> Option<(PoolJob, bool)> {
    // Allow one ordinary save between registrations under continuous load.
    if last_was_registration && let Ok(job) = saves.try_recv() {
        return Some((job, false));
    }
    // Drain both queues even when the dispatcher is dropped.
    crossbeam_channel::select_biased! {
        recv(registrations) -> job => job.ok().map(|job| (job, true))
            .or_else(|| saves.recv().ok().map(|job| (job, false))),
        recv(saves) -> job => job.ok().map(|job| (job, false))
            .or_else(|| registrations.recv().ok().map(|job| (job, true))),
    }
}

impl IndependentRequestPool {
    fn new(name: &'static str, workers: usize, queue_capacity: usize) -> Self {
        let (pool, receiver) = Self::register(name, queue_capacity);
        pool.start_workers(receiver, workers, None);
        pool
    }

    fn lazy(name: &'static str, workers: usize, queue_capacity: usize) -> Self {
        let (mut pool, receiver) = Self::register(name, queue_capacity);
        pool.lazy_workers = Some(LazyRequestWorkers {
            receiver: Mutex::new(Some(receiver)),
            count: workers,
            started: OnceLock::new(),
        });
        pool
    }

    fn register(name: &'static str, queue_capacity: usize) -> (Self, Receiver<PoolJob>) {
        let (jobs, receiver) = bounded::<PoolJob>(queue_capacity);
        let jobs = Arc::new(jobs);
        let stats = Arc::new(Mutex::new(RequestPoolStats::default()));
        request_pools().lock().insert(
            name,
            RequestPoolTelemetry {
                stats: Arc::clone(&stats),
                jobs: Arc::downgrade(&jobs),
                queue_capacity: queue_capacity as u32,
            },
        );
        (
            Self {
                name,
                jobs,
                stats,
                lazy_workers: None,
                deferred_count: Arc::new(AtomicUsize::new(0)),
                deferred_bytes: Arc::new(AtomicUsize::new(0)),
            },
            receiver,
        )
    }

    // Separate admission keeps registrations out of the bulk backlog, including
    // deferred requests on the same connection. One writer still owns both queues.
    fn task_saves() -> (Self, Self) {
        let (saves, receiver) = Self::register("task-save", TASK_SAVE_REQUEST_QUEUE);
        let (registrations, priority) = Self::register("task-registration", 8);
        saves.start_workers(receiver, 1, Some((priority, registrations.stats.clone())));
        registrations.stats.lock().workers = saves.stats.lock().workers;
        (saves, registrations)
    }

    fn start_workers(
        &self,
        receiver: Receiver<PoolJob>,
        workers: usize,
        priority: Option<(Receiver<PoolJob>, Arc<Mutex<RequestPoolStats>>)>,
    ) {
        let mut started_workers = 0;
        let name = self.name;
        for index in 0..workers {
            let receiver = receiver.clone();
            let normal_stats = Arc::clone(&self.stats);
            let priority = priority.clone();
            let worker_name = format!("goddard-daemon-{name}-{index}");
            if let Err(error) = std::thread::Builder::new()
                .name(worker_name.clone())
                .spawn(move || {
                    let phases = PhaseCapture::default();
                    let mut last_was_registration = false;
                    loop {
                        let (job, pool_stats) = if let Some((urgent, stats)) = &priority {
                            let Some((job, registration)) =
                                next_task_save(&receiver, urgent, last_was_registration)
                            else {
                                break;
                            };
                            last_was_registration = registration;
                            (job, if registration { stats } else { &normal_stats })
                        } else {
                            let Ok(job) = receiver.recv() else { break };
                            (job, &normal_stats)
                        };
                        let started = Instant::now();
                        let submission = job.submission.expect("submitted jobs have timing");
                        let admitted = job.admitted.expect("queued jobs have admission time");
                        let admission = admitted.duration_since(submission.started);
                        let queuing = started.duration_since(admitted);
                        let admission_ms = admission.as_millis() as u64;
                        let queue_ms = queuing.as_millis() as u64;
                        {
                            let mut stats = pool_stats.lock();
                            stats.waiting.remove(&submission.sequence);
                            let command = stats.command(&job.label);
                            command.queued = command.queued.saturating_sub(1);
                            command.queue_ms += queue_ms;
                            command.max_queue_ms = command.max_queue_ms.max(queue_ms);
                            stats.running.push(RunningJob {
                                worker: worker_name.clone(),
                                label: job.label.clone(),
                                started,
                                sequence: submission.sequence,
                                admission_ms,
                                queue_ms,
                                phases: phases.clone(),
                                outlier_logged: false,
                            });
                        }
                        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            phases.run(job.run)
                        }))
                        .unwrap_or(RequestTimingOutcome::Panicked);
                        let run = started.elapsed();
                        let run_ms = run.as_millis() as u64;
                        let slow = (admission + queuing + run >= SLOW_REQUEST
                            || outcome == RequestTimingOutcome::Panicked)
                            .then(|| RequestTimingSample {
                                sequence: submission.sequence,
                                operation: job.label.clone(),
                                at_ms: timestamp_ms(),
                                admission_ms,
                                queue_ms,
                                worker_ms: run_ms,
                                phase: None,
                                phase_ms: None,
                                completed_phases_ms: phases.take_completed(),
                                outcome: Some(outcome),
                            });
                        {
                            let mut stats = pool_stats.lock();
                            stats.running.retain(|job| job.worker != worker_name);
                            let command = stats.command(&job.label);
                            command.completed += 1;
                            command.run_ms += run_ms;
                            command.max_run_ms = command.max_run_ms.max(run_ms);
                            if let Some(slow) = slow {
                                stats.record_slow(slow);
                            }
                        }
                        if outcome == RequestTimingOutcome::Panicked {
                            eprintln!(
                                "daemon {worker_name} request worker recovered from a panic"
                            );
                        }
                        if run_ms >= OUTLIER_JOB_RUN.as_millis() as u64 {
                            eprintln!(
                                "goddard-daemon: {name} request `{}` held a worker for {run_ms}ms",
                                job.label
                            );
                        }
                    }
                })
            {
                eprintln!("could not start daemon request worker: {error}");
            } else {
                started_workers += 1;
            }
        }
        self.stats.lock().workers = started_workers;
    }

    fn start_lazy_workers(&self) {
        if let Some(lazy) = &self.lazy_workers {
            lazy.started.get_or_init(|| {
                let receiver = lazy.receiver.lock().take().expect("new pool has a receiver");
                self.start_workers(receiver, lazy.count, None);
            });
        }
    }

    fn submit(&self, mut job: PoolJob) -> Result<(), crossbeam_channel::SendTimeoutError<PoolJob>> {
        let label = job.label.clone();
        let submission = self.record_submission_start(&mut job);
        // Reserve a send slot before stamping admission. A blocking send
        // would otherwise count capacity wait as execution-queue time.
        let mut select = crossbeam_channel::Select::new();
        select.send(&self.jobs);
        let result = match select.select_deadline(submission.started + POOL_SUBMIT_WAIT) {
            Ok(slot) => {
                job.admitted = Some(Instant::now());
                slot.send(&self.jobs, job)
                    .map_err(|error| crossbeam_channel::SendTimeoutError::Disconnected(error.0))
            }
            Err(_) => Err(crossbeam_channel::SendTimeoutError::Timeout(job)),
        };
        let outcome = match &result {
            Ok(()) => None,
            Err(crossbeam_channel::SendTimeoutError::Timeout(_)) => {
                Some(RequestTimingOutcome::AdmissionBusy)
            }
            Err(crossbeam_channel::SendTimeoutError::Disconnected(_)) => {
                Some(RequestTimingOutcome::WorkersUnavailable)
            }
        };
        self.record_submission_result(&label, submission, outcome);
        result
    }

    #[cfg(test)]
    fn try_submit(&self, mut job: PoolJob) -> Result<(), crossbeam_channel::TrySendError<PoolJob>> {
        let label = job.label.clone();
        let submission = self.record_submission_start(&mut job);
        let result = self.try_admit(job);
        let outcome = match &result {
            Ok(()) => None,
            Err(crossbeam_channel::TrySendError::Full(_)) => {
                Some(RequestTimingOutcome::AdmissionBusy)
            }
            Err(crossbeam_channel::TrySendError::Disconnected(_)) => {
                Some(RequestTimingOutcome::WorkersUnavailable)
            }
        };
        self.record_submission_result(&label, submission, outcome);
        result
    }

    fn try_admit(&self, mut job: PoolJob) -> Result<(), crossbeam_channel::TrySendError<PoolJob>> {
        job.admitted = Some(Instant::now());
        self.jobs.try_send(job)
    }

    fn record_submission_start(&self, job: &mut PoolJob) -> PoolSubmission {
        let mut stats = self.stats.lock();
        stats.submits += 1;
        let submission = PoolSubmission {
            sequence: stats.submits,
            started: Instant::now(),
        };
        let command = stats.command(&job.label);
        command.submits += 1;
        // Count before sending so a worker that receives immediately can
        // balance the pickup decrement.
        command.queued += 1;
        stats
            .waiting
            .insert(submission.sequence, submission.started);
        job.submission = Some(submission);
        drop(stats);
        // Start optional workers inside the first submission's admission time.
        // Every submitting connection waits for the same one-time startup.
        self.start_lazy_workers();
        submission
    }

    fn record_submission_result(
        &self,
        label: &str,
        submission: PoolSubmission,
        outcome: Option<RequestTimingOutcome>,
    ) {
        let wait_ms = submission.started.elapsed().as_millis() as u64;
        let mut stats = self.stats.lock();
        // Sub-millisecond admission found queue capacity without observable
        // waiting; longer admission time is accumulated for the sample.
        if wait_ms >= 1 {
            stats.waited += 1;
            stats.wait_ms += wait_ms;
            stats.max_wait_ms = stats.max_wait_ms.max(wait_ms);
        }
        if let Some(outcome) = outcome {
            stats.rejected += 1;
            stats.waiting.remove(&submission.sequence);
            let command = stats.command(label);
            command.queued = command.queued.saturating_sub(1);
            command.rejected += 1;
            stats.record_slow(RequestTimingSample {
                sequence: submission.sequence,
                operation: label.to_owned(),
                at_ms: timestamp_ms(),
                admission_ms: wait_ms,
                queue_ms: 0,
                worker_ms: 0,
                phase: None,
                phase_ms: None,
                completed_phases_ms: BTreeMap::new(),
                outcome: Some(outcome),
            });
        }
    }

    fn reserve_deferred(&self, encoded_bytes: usize) -> Option<DeferredAdmissionSlot> {
        self.deferred_count
            .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < POOL_DEFERRED_ADMISSIONS_PER_POOL).then_some(count + 1)
            })
            .ok()?;

        let bytes_reserved = encoded_bytes <= POOL_DEFERRED_BYTES_PER_POOL
            && self
                .deferred_bytes
                .try_update(Ordering::AcqRel, Ordering::Acquire, |bytes| {
                    bytes
                        .checked_add(encoded_bytes)
                        .filter(|next| *next <= POOL_DEFERRED_BYTES_PER_POOL)
                })
                .is_ok();
        if !bytes_reserved {
            self.deferred_count.fetch_sub(1, Ordering::AcqRel);
            return None;
        }

        self.stats.lock().deferred += 1;
        Some(DeferredAdmissionSlot {
            stats: Arc::clone(&self.stats),
            count: self.deferred_count.clone(),
            bytes: self.deferred_bytes.clone(),
            encoded_bytes,
        })
    }
}

struct DeferredAdmissionSlot {
    stats: Arc<Mutex<RequestPoolStats>>,
    count: Arc<AtomicUsize>,
    bytes: Arc<AtomicUsize>,
    encoded_bytes: usize,
}

impl Drop for DeferredAdmissionSlot {
    fn drop(&mut self) {
        self.count.fetch_sub(1, Ordering::AcqRel);
        self.bytes.fetch_sub(self.encoded_bytes, Ordering::AcqRel);
        let mut stats = self.stats.lock();
        stats.deferred = stats.deferred.saturating_sub(1);
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum RequestPoolKind {
    Heavy = 0,
    Control,
    LongControl,
    Health,
    Navigation,
    FileTree,
    TaskSave,
    TaskRegistration,
    Resource,
    ResourceCleanup,
    ArchiveSnapshot,
    PullRequestLookup,
    ProviderUsage,
    ProviderProbe,
    ResourceInventory,
    WhistleStatus,
    ProviderVersion,
    UpstreamFetch,
    ProjectFileIndex,
    ProviderHistory,
    SlashCatalog,
    Evaluation,
    WorktreeRemoval,
    NotificationPoll,
    ArchivePreview,
    UsageHistory,
    LandingControl,
}

impl RequestPoolKind {
    const COUNT: usize = Self::LandingControl as usize + 1;

    fn pool(self, dispatcher: &RequestDispatcher) -> &IndependentRequestPool {
        match self {
            Self::Heavy => &dispatcher.heavy_requests,
            Self::Control => &dispatcher.control_requests,
            Self::LongControl => &dispatcher.long_control_requests,
            Self::Health => &dispatcher.health_requests,
            Self::WhistleStatus => &dispatcher.whistle_status_requests,
            Self::Navigation => &dispatcher.navigation_requests,
            Self::LandingControl => &dispatcher.landing_controls,
            Self::FileTree => &dispatcher.file_tree_requests,
            Self::ProjectFileIndex => &dispatcher.project_file_indexes,
            Self::TaskSave => &dispatcher.task_save_requests,
            Self::TaskRegistration => &dispatcher.task_registration_requests,
            Self::Resource => &dispatcher.resource_requests,
            Self::ResourceCleanup => &dispatcher.resource_cleanup_requests,
            Self::ResourceInventory => &dispatcher.resource_inventory_requests,
            Self::ArchiveSnapshot => &dispatcher.archive_snapshot_requests,
            Self::ArchivePreview => &dispatcher.archive_previews,
            Self::WorktreeRemoval => &dispatcher.worktree_removals,
            Self::NotificationPoll => &dispatcher.notification_polls,
            Self::PullRequestLookup => &dispatcher.pull_request_lookups,
            Self::UpstreamFetch => &dispatcher.upstream_fetches,
            Self::ProviderUsage => &dispatcher.provider_usage,
            Self::UsageHistory => &dispatcher.usage_history,
            Self::ProviderProbe => &dispatcher.provider_probes,
            Self::ProviderVersion => &dispatcher.provider_versions,
            Self::ProviderHistory => &dispatcher.provider_history_refreshes,
            Self::SlashCatalog => &dispatcher.slash_catalogs,
            Self::Evaluation => &dispatcher.evaluations,
        }
    }

    const fn index(self) -> usize {
        self as usize
    }

    fn busy_message(self) -> &'static str {
        match self {
            Self::Heavy => "daemon is busy with subprocess-heavy work; retry shortly",
            Self::Resource => "daemon is busy processing resource reservations; retry shortly",
            Self::ResourceCleanup => {
                "daemon is busy releasing resource reservations; retry shortly"
            }
            _ => "daemon is busy processing requests; retry shortly",
        }
    }

    fn unavailable_message(self) -> &'static str {
        match self {
            Self::Heavy => "daemon subprocess request workers are unavailable",
            _ => "daemon request workers are unavailable",
        }
    }
}

struct PendingPoolAdmission {
    pool: RequestPoolKind,
    job: Option<PoolJob>,
    request_id: Uuid,
    session_id: Uuid,
    deadline: Instant,
    slot: DeferredAdmissionSlot,
}

#[derive(Default)]
struct ConnectionDispatchState {
    pending: VecDeque<PendingPoolAdmission>,
    responses: VecDeque<ServerMessage>,
}

impl ConnectionDispatchState {
    fn has_pending_pool(&self, pool: RequestPoolKind) -> bool {
        self.pending.iter().any(|pending| pending.pool == pool)
    }

    fn submit_or_defer(
        &mut self,
        kind: RequestPoolKind,
        pool: &IndependentRequestPool,
        mut job: PoolJob,
        request_id: Uuid,
        session_id: Uuid,
        encoded_bytes: usize,
    ) -> Result<(), RpcError> {
        let label = job.label.clone();
        let submission = pool.record_submission_start(&mut job);

        if self.has_pending_pool(kind) {
            return self.defer(
                kind,
                pool,
                job,
                request_id,
                session_id,
                encoded_bytes,
                submission,
            );
        }

        match pool.try_admit(job) {
            Ok(()) => {
                pool.record_submission_result(&label, submission, None);
                Ok(())
            }
            Err(crossbeam_channel::TrySendError::Full(job)) => self.defer(
                kind,
                pool,
                job,
                request_id,
                session_id,
                encoded_bytes,
                submission,
            ),
            Err(crossbeam_channel::TrySendError::Disconnected(_job)) => {
                pool.record_submission_result(
                    &label,
                    submission,
                    Some(RequestTimingOutcome::WorkersUnavailable),
                );
                Err(RpcError::from(anyhow::anyhow!(kind.unavailable_message())))
            }
        }
    }

    fn defer(
        &mut self,
        kind: RequestPoolKind,
        pool: &IndependentRequestPool,
        job: PoolJob,
        request_id: Uuid,
        session_id: Uuid,
        encoded_bytes: usize,
        submission: PoolSubmission,
    ) -> Result<(), RpcError> {
        let label = job.label.clone();
        let Some(slot) = pool.reserve_deferred(encoded_bytes) else {
            pool.record_submission_result(
                &label,
                submission,
                Some(RequestTimingOutcome::AdmissionBusy),
            );
            return Err(RpcError::admission_busy(kind.busy_message()));
        };
        self.pending.push_back(PendingPoolAdmission {
            pool: kind,
            job: Some(job),
            request_id,
            session_id,
            deadline: submission.started + POOL_SUBMIT_WAIT,
            slot,
        });
        Ok(())
    }

    fn queue_error(
        &mut self,
        request_id: Uuid,
        session_id: Uuid,
        hub: &Arc<Hub>,
        error: RpcError,
    ) -> bool {
        let response = dispatch_error_message(request_id, session_id, hub, error);
        let Some(response) = response else {
            return true;
        };
        if self.responses.len() >= MAX_PENDING_ADMISSION_ERRORS {
            return false;
        }
        self.responses.push_back(response);
        true
    }

    fn retry_pending(
        &mut self,
        dispatcher: &RequestDispatcher,
        hub: &Arc<Hub>,
        deliver_errors: bool,
    ) -> bool {
        let attempts = self.pending.len();
        let mut blocked = [false; RequestPoolKind::COUNT];
        let mut can_continue = true;

        for remaining in (1..=attempts).rev() {
            if deliver_errors && self.responses.len() >= MAX_PENDING_ADMISSION_ERRORS {
                // The unvisited entries precede the blocked entries we already
                // moved to the back. Restore their order before yielding.
                self.pending.rotate_left(remaining);
                break;
            }
            let Some(mut pending) = self.pending.pop_front() else {
                break;
            };
            if !can_continue {
                self.pending.push_back(pending);
                continue;
            }

            let pool = pending.pool.pool(dispatcher);
            let job = pending
                .job
                .as_ref()
                .expect("pending admission owns a job until accepted");
            let label = job.label.clone();
            let submission = job.submission.expect("pending jobs have a submission time");
            if Instant::now() >= pending.deadline {
                pool.record_submission_result(
                    &label,
                    submission,
                    Some(RequestTimingOutcome::AdmissionBusy),
                );
                drop(pending.slot);
                if deliver_errors {
                    can_continue = self.queue_error(
                        pending.request_id,
                        pending.session_id,
                        hub,
                        RpcError::admission_busy(pending.pool.busy_message()),
                    );
                } else {
                    let _ = dispatch_error_message(
                        pending.request_id,
                        pending.session_id,
                        hub,
                        RpcError::admission_busy(pending.pool.busy_message()),
                    );
                }
                continue;
            }

            if blocked[pending.pool.index()] {
                self.pending.push_back(pending);
                continue;
            }

            let job = pending
                .job
                .take()
                .expect("pending admission owns a job until accepted");
            match pool.try_admit(job) {
                Ok(()) => {
                    pool.record_submission_result(&label, submission, None);
                    drop(pending.slot);
                }
                Err(crossbeam_channel::TrySendError::Full(job)) => {
                    pending.job = Some(job);
                    blocked[pending.pool.index()] = true;
                    self.pending.push_back(pending);
                }
                Err(crossbeam_channel::TrySendError::Disconnected(_job)) => {
                    pool.record_submission_result(
                        &label,
                        submission,
                        Some(RequestTimingOutcome::WorkersUnavailable),
                    );
                    drop(pending.slot);
                    if deliver_errors {
                        can_continue = self.queue_error(
                            pending.request_id,
                            pending.session_id,
                            hub,
                            RpcError::from(anyhow::anyhow!(pending.pool.unavailable_message())),
                        );
                    } else {
                        let _ = dispatch_error_message(
                            pending.request_id,
                            pending.session_id,
                            hub,
                            RpcError::from(anyhow::anyhow!(pending.pool.unavailable_message())),
                        );
                    }
                }
            }
        }

        can_continue
    }

    fn finish_after_disconnect(&mut self, dispatcher: &RequestDispatcher, hub: &Arc<Hub>) {
        while !self.pending.is_empty() {
            self.retry_pending(dispatcher, hub, false);
            if !self.pending.is_empty() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}
const MAX_REPLAY_EVENTS_PER_SESSION: usize = 2048;
/// Per-subscriber cap on queued daemon messages. A subscriber that falls this
/// far behind live events is dropped instead of buffered for, so a stalled
/// client cannot make the daemon's heap grow at the stream rate forever.
/// (Max 8 replaying runtimes at `MAX_REPLAY_EVENTS_PER_SESSION` fits; an
/// overflow during replay or live emission closes the connection and the
/// client reconnects from its last replayed cursor.)
const MAX_QUEUED_MESSAGES_PER_SUBSCRIBER: usize = 16384;
const MAX_CACHED_RESPONSES: usize = 2048;
/// Responses are cached by request id so a client that missed a reply can
/// fetch it after reconnecting. Caching is bounded by bytes as well as count:
/// outcomes such as a hydrated session can be megabytes, and a count-only cap
/// would let a handful of them pin hundreds of megabytes in the daemon.
const MAX_CACHED_RESPONSE_BYTES: usize = 24 * 1024 * 1024;
const NATIVE_CLIENT_HEADER: &str = "x-waku-client";
const NATIVE_CLIENT_HEADER_VALUE: &str = "native";

#[derive(Clone, Debug, Default)]
pub struct ServerOptions {
    /// Browser WebSocket handshakes carry an Origin header. Most native clients
    /// do not; React Native does and identifies itself with `x-waku-client`.
    /// An empty set therefore still permits native clients only.
    pub allowed_origins: HashSet<String>,
    /// Only a daemon owned by the desktop process should accept the global
    /// shutdown control message. Service-managed daemons keep running when an
    /// authenticated client disconnects.
    pub allow_shutdown: bool,
    /// Commit the daemon binary was built from, reported in the hello so a
    /// connected client can show exactly which source is serving it.
    pub build_commit: Option<String>,
}

struct ConnectionPermit(Arc<AtomicUsize>);

impl Drop for ConnectionPermit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Cancellation of one executing mailbox request. The binding captures the
/// validated driver owner; it must only enqueue a signal, never wait for I/O or
/// mutate lifecycle state. Cleanup and replies still run in mailbox order.
#[derive(Default)]
pub struct RuntimeCancellation {
    cancelled: AtomicBool,
    interrupt: Mutex<Option<RuntimeInterrupt>>,
    operation_settled: AtomicBool,
    signalled_operation: Option<Arc<RuntimeCancellation>>,
}

struct RuntimeInterrupt {
    runtime_id: Uuid,
    signal: Arc<dyn Fn() + Send + Sync>,
}

impl RuntimeCancellation {
    pub fn bind_runtime(&self, runtime_id: Uuid, signal: impl Fn() + Send + Sync + 'static) {
        let mut interrupt = self.interrupt.lock();
        debug_assert!(interrupt.is_none(), "one request binds one driver owner");
        *interrupt = Some(RuntimeInterrupt {
            runtime_id,
            signal: Arc::new(signal),
        });
    }

    /// Serialize only the final nonblocking provider enqueue with Stop.
    /// Preparation and synchronous provider waits must stay outside this gate.
    pub fn deliver<T>(&self, enqueue: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
        let _interrupt = self.interrupt.lock();
        self.check()?;
        enqueue()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Called only after this operation has reconciled its result and cleanup.
    /// The queued Stop may then succeed even if that exact runtime retired.
    pub fn settle_operation(&self) {
        // Record completion even when Stop arrives in the final interval
        // before the mailbox releases this active request.
        self.operation_settled.store(true, Ordering::Release);
    }

    pub fn signalled_operation_settled(&self) -> bool {
        self.signalled_operation
            .as_ref()
            .is_some_and(|operation| operation.operation_settled.load(Ordering::Acquire))
    }

    fn check(&self) -> anyhow::Result<()> {
        if self.is_cancelled() {
            Err(waku_drivers::driver::EnqueueStopped.into())
        } else {
            Ok(())
        }
    }

    fn signal(&self, runtime_id: Uuid) -> bool {
        let signal = {
            let interrupt = self.interrupt.lock();
            let Some(interrupt) = interrupt.as_ref() else {
                return false;
            };
            if interrupt.runtime_id != runtime_id {
                return false;
            }
            self.cancelled.store(true, Ordering::Release);
            interrupt.signal.clone()
        };
        signal();
        true
    }
}

pub trait Backend: Send + Sync + 'static {
    /// Prepare a worktree claim on the checkpoint admission thread before
    /// handing the capture to a worker.
    fn prepare_checkpoint(
        self: Arc<Self>,
        _request: &Request,
    ) -> Option<anyhow::Result<CheckpointWait>> {
        None
    }

    /// Resolve a scoped agent credential to the Waku task that owns it. The
    /// default answers for backends without an agent surface.
    fn authenticate_agent(&self, token: &str) -> Option<Uuid> {
        let _ = token;
        None
    }

    /// Whether a paired client's minted token authenticates as a full
    /// client. The default answers for backends without a pairing store.
    fn authenticate_paired(&self, token: &str) -> bool {
        let _ = token;
        false
    }

    /// Queue a device name for a local pairing decision and wait for it.
    /// Runs on the connection's own thread. The default declines — pairing
    /// exists only where the backend stores minted tokens.
    fn request_pair(&self, device_name: &str, transport: &str) -> waku_base::pairing::PairReply {
        let _ = (device_name, transport);
        waku_base::pairing::PairReply::Declined {
            message: "this daemon does not support pairing".into(),
        }
    }

    /// Where the pairing document's `PairingChanged` broadcast is
    /// installed — `serve` sets this before accepting connections.
    fn set_pairing_sink(&self, _sink: PairingSink) {}

    /// The name granted clients and LAN browsers see for this daemon.
    fn daemon_name(&self) -> String {
        "Goddard".into()
    }

    /// The `(name, instance_id)` a non-loopback listener advertises over
    /// DNS-SD. `None` (the default) suppresses the advertisement entirely.
    fn lan_advertisement(&self) -> Option<(String, String)> {
        None
    }

    /// Record the port a runtime-opened non-loopback listener bound, so LAN
    /// discovery can report it. `None` once that listener closes.
    fn note_exposed_port(&self, _port: Option<u16>) {}

    /// Kick any lazily-started reachability surfaces awake — `serve` calls
    /// this when it binds a non-loopback listener, since being reachable
    /// is exactly when LAN discovery matters.
    fn kickstart_reachability(&self) {}

    /// `agent` is `Some` when the connection authenticated with a scoped
    /// agent credential; the id names the sending Waku task, which the
    /// backend uses for provenance.
    fn handle(
        &self,
        request: Request,
        events: EventSink,
        agent: Option<Uuid>,
    ) -> anyhow::Result<ResponsePayload>;

    fn handle_with_cancellation(
        &self,
        request: Request,
        events: EventSink,
        agent: Option<Uuid>,
        _cancellation: &RuntimeCancellation,
    ) -> anyhow::Result<ResponsePayload> {
        self.handle(request, events, agent)
    }

    /// Unsupported backends refuse owner-requested idle shutdown by default.
    fn prepare_idle_shutdown(&self, _owner: Uuid, _request: Uuid) -> Option<Uuid> {
        None
    }
    fn commit_idle_shutdown(&self, _owner: Uuid, _fence: Uuid, _signal: &dyn Fn()) -> bool {
        false
    }
    fn release_idle_shutdown(&self, _owner: Uuid, _fence: Uuid) {}
    fn disconnect_idle_shutdown(&self, _owner: Uuid) {}

    fn shutdown(&self) {}

    /// Where async friend/share events are delivered once the hub exists —
    /// `serve` installs this before accepting connections.
    fn set_friends_sink(&self, _sink: FriendsSink) {}

    /// Where the share layer reports session-catalog mutations (a transfer
    /// session materialized outside any client request).
    fn set_task_state_sink(&self, _sink: TaskNotifier) {}

    /// Where the automation scheduler publishes document changes — `serve`
    /// installs this before accepting connections.
    fn set_automations_sink(&self, _sink: AutomationsSink) {}

    /// Root event sink for work the backend initiates without a client
    /// request — a scheduled automation dispatching a run.
    fn set_event_source(&self, _events: EventSink) {}

    /// Where the share layer reports QA review state moving — here or on
    /// a friend's machine.
    fn set_review_notifier(&self, _notifier: ReviewNotifier) {}

    /// Where the hub registers per-session event streams for friends
    /// watching shared sessions — installed by `serve` once the hub exists.
    fn set_session_streamer(&self, _streamer: SessionStreamer) {}

    /// Where friend-session updates arriving from peer subscriptions are
    /// published — the hub turns them into `ServerMessage`s for clients.
    fn set_friend_session_sink(&self, _sink: FriendSessionSink) {}

    /// A plain-HTTP `POST /automations/{id}/trigger?key=…` on the daemon
    /// listener. Backends without automations report every id as unknown.
    fn trigger_automation_webhook(
        &self,
        automation_id: Uuid,
        key: &str,
    ) -> anyhow::Result<Option<waku_protocol::automations::AutomationRun>> {
        let _ = (automation_id, key);
        Ok(None)
    }
}

#[derive(Clone)]
pub struct EventSink {
    session_id: Uuid,
    runtime_id: Uuid,
    hub: Arc<Hub>,
    /// The subscriber this request arrived on; `settings_changed` skips it —
    /// the initiator already holds the document it sent. `u64::MAX` is the
    /// "no source" sentinel agent connections and tests use.
    source_subscriber_id: u64,
}

impl waku_drivers::integrations::IntegrationEventSink for EventSink {
    fn settings_changed(&self, settings: waku_protocol::DaemonSettings) {
        EventSink::settings_changed(self, settings)
    }

    fn with_source_subscriber(self, id: u64) -> Self {
        EventSink::with_source_subscriber(self, id)
    }
}

impl waku_exec::terminal::TerminalEventSink for EventSink {
    fn send_ephemeral(&self, event: WireDriverEvent) -> anyhow::Result<()> {
        EventSink::send_ephemeral(self, event)
    }
}

impl EventSink {
    /// Queue invalidations are private to the connection that inspected it.
    pub fn landing_queue_changed(&self, queue_id: Uuid, revision: u64) -> bool {
        let mut state = self.hub.state.lock();
        let Some(subscriber) = state.subscribers.get(&self.source_subscriber_id) else {
            return false;
        };
        if subscriber.session_filter.is_some() {
            return false;
        }
        if subscriber
            .messages
            .try_send(ServerMessage::LandingQueueChanged { queue_id, revision })
            .is_ok()
        {
            return true;
        }
        let _ = subscriber.kicked.try_send(());
        state.subscribers.remove(&self.source_subscriber_id);
        false
    }
    /// Change only the requesting connection's observation, never the runtime.
    pub fn set_task_view(
        &self,
        detail: bool,
        generation: u64,
        payloads: waku_protocol::transcript::TaskViewPayloadInterest,
    ) -> bool {
        let mut state = self.hub.state.lock();
        if let Some(subscriber) = state.subscribers.get_mut(&self.source_subscriber_id) {
            let views = subscriber.task_views.get_or_insert_with(Default::default);
            if !self.session_id.is_nil() {
                if views
                    .get(&self.session_id)
                    .is_some_and(|(current, ..)| *current >= generation)
                {
                    return false;
                }
                views.insert(self.session_id, (generation, detail, payloads));
            }
            return true;
        }
        false
    }

    /// Existing desktop completion orchestration needs one coherent final
    /// projection. Only explicit control attachments need that one-shot copy.
    pub fn needs_settlement_snapshot(&self) -> bool {
        self.hub
            .state
            .lock()
            .subscribers
            .values()
            .any(|subscriber| {
                subscriber
                    .task_views
                    .as_ref()
                    .and_then(|views| views.get(&self.session_id))
                    .is_some_and(|(_, detail, _)| !detail)
            })
    }

    pub fn restore_task_attention(&self) {
        let events = self
            .hub
            .state
            .lock()
            .task_attention
            .get(&self.session_id)
            .map(|attention| attention.snapshot())
            .unwrap_or_default();
        for event in events {
            self.send_to(self.source_subscriber_id, event);
        }
    }

    pub fn restore_task_output(&self) -> anyhow::Result<()> {
        let items = self
            .hub
            .state
            .lock()
            .task_output
            .get(&self.session_id)
            .map(|output| output.snapshot())
            .unwrap_or_default();
        for item in items {
            self.send_to(
                self.source_subscriber_id,
                waku_protocol::event_to_wire(waku_protocol::model::DriverEvent::BackgroundWork(
                    waku_protocol::model::BackgroundWorkEvent::Upsert(item),
                ))?,
            );
        }
        Ok(())
    }

    /// Only the requesting connection can withdraw its interest in a refresh.
    pub fn observes_task_detail(&self) -> bool {
        self.hub
            .state
            .lock()
            .subscribers
            .get(&self.source_subscriber_id)
            .and_then(|subscriber| subscriber.task_views.as_ref())
            .and_then(|views| views.get(&self.session_id))
            .is_some_and(|(_, detail, _)| *detail)
    }

    pub fn task_views_enabled(&self) -> bool {
        self.hub
            .state
            .lock()
            .subscribers
            .get(&self.source_subscriber_id)
            .is_some_and(|subscriber| subscriber.task_views.is_some())
    }

    pub fn send(&self, event: WireDriverEvent) -> anyhow::Result<()> {
        self.hub.emit(self.session_id, self.runtime_id, event, true);
        Ok(())
    }

    /// Push the daemon's settings document to every subscribed client except
    /// the request's own connection — the initiator already holds the
    /// document it sent.
    pub fn settings_changed(&self, settings: waku_protocol::DaemonSettings) {
        self.hub
            .settings_changed(settings, self.source_subscriber_id);
    }

    /// The connection the in-flight request arrived on. The dispatcher sets
    /// this so broadcasts the request triggers can skip their source.
    pub fn with_source_subscriber(mut self, id: u64) -> Self {
        self.source_subscriber_id = id;
        self
    }

    /// Broadcast a `boss speak` request to every subscribed client but the
    /// caller's own connection. Returns the connection count it reached;
    /// clients with no voice feature receive it and ignore it.
    pub fn speech_requested(&self, request_id: Uuid, parts: Vec<String>) -> usize {
        self.hub
            .broadcast_speech(request_id, parts, Some(self.source_subscriber_id))
    }

    /// Ask connected desktop clients to open a task's terminal tab.
    pub fn task_terminal_requested(&self, session_id: Uuid) {
        let mut state = self.hub.state.lock();
        Hub::broadcast(
            &mut state,
            &ServerMessage::TaskTerminalRequested { session_id },
            Some(self.source_subscriber_id),
        );
    }

    /// Ask connected desktop clients to preview a validated task wireframe.
    pub fn wireframe_preview_requested(&self, session_id: Uuid, path: String) {
        let mut state = self.hub.state.lock();
        Hub::broadcast(
            &mut state,
            &ServerMessage::WireframePreviewRequested { session_id, path },
            None,
        );
    }

    pub fn wireframe_comments_changed(&self, session_id: Uuid, document: String) {
        let mut state = self.hub.state.lock();
        Hub::broadcast(
            &mut state,
            &ServerMessage::WireframeCommentsChanged {
                session_id,
                document,
            },
            None,
        );
    }

    /// Ask connected clients to open a URL in the boss chat's right panel.
    pub fn boss_browse_requested(
        &self,
        request_id: Uuid,
        session_id: Uuid,
        url: String,
        title: Option<String>,
    ) {
        self.hub
            .broadcast_boss_browse(request_id, session_id, url, title, None)
    }

    /// Emit an event to exactly one subscriber — the client connection the
    /// request is attributed to. Unlike `send` the event never joins the
    /// replay journal: a one-client intent must not resurface in other
    /// clients on resubscribe. Returns false when the subscriber is gone
    /// (or the sink's runtime is stale), so the caller can fall back to
    /// the broadcast.
    pub fn send_to(&self, subscriber_id: u64, event: WireDriverEvent) -> bool {
        self.hub
            .emit_to(self.session_id, self.runtime_id, event, subscriber_id)
    }

    /// Broadcast a live-only event without retaining it in the replay journal.
    /// High-volume PTY output is meaningful only to a terminal emulator that
    /// is currently attached; replaying raw chunks into a fresh emulator would
    /// also retain an unbounded terminal transcript in daemon memory.
    pub fn send_ephemeral(&self, event: WireDriverEvent) -> anyhow::Result<()> {
        self.hub
            .emit(self.session_id, self.runtime_id, event, false);
        Ok(())
    }

    /// A sink bound to a private hub — events go nowhere. Fallback for code
    /// paths that run before `serve` installs the real event source (tests,
    /// a backend constructed without a server).
    pub fn detached() -> EventSink {
        EventSink {
            session_id: Uuid::nil(),
            runtime_id: Uuid::nil(),
            hub: Arc::new(Hub::default()),
            source_subscriber_id: u64::MAX,
        }
    }

    /// Retarget this sink at another session/runtime pair. Agent commands
    /// are addressed by the request's own ids, but the events they generate
    /// belong to the target session's stream.
    pub fn for_session(&self, session_id: Uuid, runtime_id: Uuid) -> EventSink {
        EventSink {
            session_id,
            runtime_id,
            hub: self.hub.clone(),
            source_subscriber_id: self.source_subscriber_id,
        }
    }

    /// Register a runtime the request itself did not start — an agent
    /// command cold-starting a stored task — and retarget this sink at it.
    pub fn begin_session_runtime(&self, session_id: Uuid, runtime_id: Uuid) -> EventSink {
        self.hub.begin_runtime(session_id, runtime_id);
        self.for_session(session_id, runtime_id)
    }

    /// Retire the runtime this sink currently targets, e.g. when a runtime
    /// it just started fails before its first event.
    pub fn end_session_runtime(&self) {
        self.hub.end_runtime(self.session_id, Some(self.runtime_id));
    }

    /// The connection that carried this request — a terminal channel's
    /// events route to it exclusively once claimed.
    pub fn source_subscriber_id(&self) -> u64 {
        self.source_subscriber_id
    }

    /// A weak reference whose lifetime follows the request's subscription.
    /// Detached requests have no subscription. A disconnected source returns
    /// an expired reference so late work cannot take ownership again.
    pub fn source_subscription(&self) -> Option<Weak<()>> {
        (self.source_subscriber_id != u64::MAX).then(|| {
            self.hub.state.lock().subscribers.get(&self.source_subscriber_id)
                .map_or_else(Weak::new, |subscriber| Arc::downgrade(&subscriber.lifetime))
        })
    }

    /// Restrict this sink's channel to the requesting connection and replay
    /// `tail` — the PTY's retained output bytes — to it first. A terminal
    /// command arriving from a different connection reclaims the channel,
    /// which is how a reconnecting client reattaches.
    pub fn claim_terminal_channel(&self, tail: Vec<u8>) {
        self.hub.claim_terminal(
            self.session_id,
            self.runtime_id,
            self.source_subscriber_id,
            tail,
        );
    }

    pub fn release_terminal_channel(&self, session_id: Uuid) {
        self.hub.release_terminal(session_id);
    }

    /// The connection currently owning a terminal channel, when it has been
    /// claimed — `Some(u64::MAX)`-less `None` also covers unclaimed channels.
    pub fn terminal_channel_owner(&self, session_id: Uuid) -> Option<u64> {
        self.hub.terminal_owner(session_id)
    }

    /// Emit the runtime-ended signal clients already understand. Used
    /// before `end_session_runtime` on teardown paths with no provider
    /// process left to report its own exit — idle eviction, forced
    /// shutdown. Without it an attached client keeps a stale driver
    /// handle, and because runtime commands are fire-and-forget the next
    /// prompt vanishes into a runtime the daemon no longer has.
    pub fn notify_runtime_ended(&self) {
        if let Ok(wire) = event_to_wire(DriverEvent::ProcessExited) {
            let _ = self.send(wire);
        }
    }

    /// Test hook: subscribe to this sink's hub the way a connected client
    /// does, so a teardown path can assert what it broadcast.
    #[cfg(any(test, feature = "test-support"))]
    pub fn tapped_events(&self) -> Receiver<ServerMessage> {
        self.tapped_connection().1
    }

    /// An authenticated client attribution for transport-boundary tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn tapped_connection(&self) -> (Self, Receiver<ServerMessage>) {
        let (messages, events) = unbounded();
        let id = self.hub.subscribe(&[], Subscriber::new(messages).0);
        (self.clone().with_source_subscriber(id), events)
    }

    /// Replay depth retained for `session_id` — tests assert a dead
    /// runtime's backlog is gone, not just unreachable.
    #[cfg(any(test, feature = "test-support"))]
    pub fn journaled_event_count(&self, session_id: Uuid) -> usize {
        self.hub
            .state
            .lock()
            .journal
            .iter()
            .filter(|((session, _), _)| *session == session_id)
            .map(|(_, events)| events.len())
            .sum()
    }
}

/// One connected client's delivery state.
struct Subscriber {
    lifetime: Arc<()>,
    messages: Sender<ServerMessage>,
    /// Signalled when an event or reply queue overflows. The connection
    /// closes so the client can reconnect and resume from its replay cursor.
    kicked: Sender<()>,
    /// When set, only `Event`s for this session reach the subscriber —
    /// friend session feeds subscribe to one session, not the journal.
    session_filter: Option<Uuid>,
    /// None preserves legacy broadcast delivery. Some opts this connection
    /// into explicit transcript interests; control events remain global.
    /// Each entry is (interest generation, detail, payload interest).
    task_views: Option<
        HashMap<
            Uuid,
            (
                u64,
                bool,
                waku_protocol::transcript::TaskViewPayloadInterest,
            ),
        >,
    >,
}

impl Subscriber {
    fn new(messages: Sender<ServerMessage>) -> (Self, Receiver<()>) {
        let (kicked, kicked_rx) = bounded(1);
        (
            Self {
                lifetime: Arc::new(()),
                messages,
                kicked,
                session_filter: None,
                task_views: None,
            },
            kicked_rx,
        )
    }

    fn for_session(messages: Sender<ServerMessage>, session_id: Uuid) -> (Self, Receiver<()>) {
        let (mut subscriber, kicked_rx) = Self::new(messages);
        subscriber.session_filter = Some(session_id);
        (subscriber, kicked_rx)
    }

    /// Whether `message` is deliverable to this subscriber.
    fn accepts(&self, message: &ServerMessage) -> bool {
        match self.session_filter {
            Some(session_id) => {
                matches!(message, ServerMessage::Event(event) if event.session_id == session_id)
            }
            None => match message {
                ServerMessage::Event(event) if event.event.is_task_detail() => {
                    self.task_views.as_ref().is_none_or(|views| {
                        views
                            .get(&event.session_id)
                            .is_some_and(|(_, detail, _)| *detail)
                    })
                }
                _ => true,
            },
        }
    }
}

#[derive(Default)]
struct HubState {
    /// Borrowed friend feeds have their own watch lifecycle and snapshots.
    external_sessions: std::collections::HashSet<Uuid>,
    task_attention: HashMap<Uuid, crate::task_views::TaskAttention>,
    task_output: HashMap<Uuid, crate::task_views::TaskOutput>,
    next_subscriber_id: u64,
    task_state_revision: u64,
    subscribers: HashMap<u64, Subscriber>,
    /// Terminal channels route events to the connection that owns the PTY
    /// rather than every subscriber — raw terminal bytes stay private to the
    /// client that opened them. Ownership moves when another connection
    /// claims the channel (a reconnect replacing a dead subscriber).
    terminal_owners: HashMap<Uuid, u64>,
    active_runtimes: HashMap<Uuid, Uuid>,
    next_sequences: HashMap<(Uuid, Uuid), u64>,
    journal: HashMap<(Uuid, Uuid), VecDeque<SequencedEvent>>,
    responses: VecDeque<(Uuid, ResponseOutcome, usize)>,
    cached_response_bytes: usize,
    catalog_projects: HashMap<Uuid, ProjectCatalogEntry>,
    catalog_sessions: HashMap<Uuid, SessionCatalogEntry>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ProjectCatalogEntry {
    name: String,
    path: std::path::PathBuf,
    created_at: u64,
}

impl From<&Project> for ProjectCatalogEntry {
    fn from(project: &Project) -> Self {
        Self {
            name: project.name.clone(),
            path: project.path.clone(),
            created_at: project.created_at,
        }
    }
}

/// The save-time diff key for the task catalog: the fields another
/// client's task list renders. Sidebar grouping stamps — archived, pinned,
/// dormant — must stay here: a save that only flips one still has to bump
/// the revision or the other client never reloads.
#[derive(Clone, Debug, Eq, PartialEq)]
struct SessionCatalogEntry {
    title: String,
    auto_title: Option<String>,
    project_id: Uuid,
    provider: ProviderKind,
    model: Option<String>,
    reasoning_effort: Option<String>,
    status: SessionStatus,
    created_at: u64,
    last_reply_at: Option<u64>,
    archived_at: Option<u64>,
    pinned_at: Option<u64>,
    dormant_at: Option<u64>,
    dormant_exempt_until: Option<u64>,
}

impl From<&AgentSession> for SessionCatalogEntry {
    fn from(session: &AgentSession) -> Self {
        Self {
            title: session.title.clone(),
            auto_title: session.auto_title.clone(),
            project_id: session.project_id,
            provider: session.provider,
            model: session.model.clone(),
            reasoning_effort: session.reasoning_effort.clone(),
            status: session.status,
            created_at: session.created_at,
            last_reply_at: session.last_reply_at,
            archived_at: session.archived_at,
            pinned_at: session.pinned_at,
            dormant_at: session.dormant_at,
            dormant_exempt_until: session.dormant_exempt_until,
        }
    }
}

struct Hub {
    epoch: Uuid,
    state: Mutex<HubState>,
}

impl Default for Hub {
    fn default() -> Self {
        Self {
            epoch: Uuid::new_v4(),
            state: Mutex::new(HubState::default()),
        }
    }
}

/// One filtered session subscription owned by the share layer — the
/// receiver yields only `ServerMessage::Event`s for its session, replayed
/// journal first. Drop unsubscribes.
pub struct SessionStream {
    pub events: Receiver<ServerMessage>,
    /// Fires if the hub drops the subscription for lagging — the feed
    /// ends so the viewer resubscribes with a fresh snapshot.
    pub kicked: Receiver<()>,
    hub: Weak<Hub>,
    subscriber_id: u64,
}

impl Drop for SessionStream {
    fn drop(&mut self) {
        if let Some(hub) = self.hub.upgrade() {
            hub.unsubscribe(self.subscriber_id);
        }
    }
}

/// Sends completed RPCs to one connection without holding a daemon worker
/// behind its socket writer. The handler caches each response before delivery.
#[derive(Clone)]
struct RequestReplies {
    messages: Sender<ServerMessage>,
    kicked: Sender<()>,
}

impl RequestReplies {
    fn send(&self, message: ServerMessage) {
        if matches!(
            self.messages.try_send(message),
            Err(crossbeam_channel::TrySendError::Full(_))
        ) {
            let _ = self.kicked.try_send(());
        }
    }

    #[cfg(test)]
    fn detached(messages: Sender<ServerMessage>) -> Self {
        Self {
            messages,
            kicked: bounded(1).0,
        }
    }
}

struct DispatchedRequest {
    request: Request,
    outgoing: RequestReplies,
    source_subscriber_id: u64,
    /// `Some` when the sending connection authenticated with a scoped agent
    /// credential; the id names the Waku task that credential belongs to.
    agent: Option<Uuid>,
    signalled_operation: Option<Arc<RuntimeCancellation>>,
    queued_bytes: Option<RuntimeQueueBytes>,
}

struct RuntimeMailbox {
    id: Uuid,
    sender: Sender<DispatchedRequest>,
    runtime: Option<RuntimeMailboxState>,
}

struct RuntimeMailboxState {
    active: Arc<Mutex<Option<Arc<RuntimeCancellation>>>>,
    queued_bytes: Arc<AtomicUsize>,
}

struct RuntimeQueueBytes {
    mailbox: Arc<AtomicUsize>,
    total: Arc<AtomicUsize>,
    bytes: usize,
}

impl RuntimeQueueBytes {
    // All producers reserve under the runtime mailbox registry lock. Workers
    // can only decrease these counters while a producer holds that lock.
    fn reserve(
        mailbox: &Arc<AtomicUsize>,
        total: &Arc<AtomicUsize>,
        bytes: usize,
    ) -> Option<Self> {
        if bytes > RUNTIME_MAILBOX_BYTES.saturating_sub(mailbox.load(Ordering::Acquire))
            || bytes > RUNTIME_TOTAL_QUEUED_BYTES.saturating_sub(total.load(Ordering::Acquire))
        {
            return None;
        }
        mailbox.fetch_add(bytes, Ordering::AcqRel);
        total.fetch_add(bytes, Ordering::AcqRel);
        Some(Self {
            mailbox: mailbox.clone(),
            total: total.clone(),
            bytes,
        })
    }
}

impl Drop for RuntimeQueueBytes {
    fn drop(&mut self) {
        self.mailbox.fetch_sub(self.bytes, Ordering::AcqRel);
        self.total.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

struct RequestDispatcher {
    backend: Arc<dyn Backend>,
    hub: Arc<Hub>,
    /// A live provider runtime is an actor owned by the daemon, not by any
    /// particular WebSocket connection. One mailbox per session preserves
    /// lifecycle order across desktop and web clients without serializing
    /// unrelated sessions or read-only requests.
    runtime_mailboxes: Arc<Mutex<HashMap<Uuid, RuntimeMailbox>>>,
    runtime_queued_bytes: Arc<AtomicUsize>,
    computer_use_mailboxes: Arc<Mutex<HashMap<Uuid, RuntimeMailbox>>>,
    heavy_requests: IndependentRequestPool,
    checkpoint_starts: CheckpointQueue,
    control_requests: IndependentRequestPool,
    long_control_requests: IndependentRequestPool,
    health_requests: IndependentRequestPool,
    whistle_status_requests: IndependentRequestPool,
    navigation_requests: IndependentRequestPool,
    landing_controls: IndependentRequestPool,
    file_tree_requests: IndependentRequestPool,
    project_file_indexes: IndependentRequestPool,
    task_save_requests: IndependentRequestPool,
    task_registration_requests: IndependentRequestPool,
    resource_requests: IndependentRequestPool,
    resource_cleanup_requests: IndependentRequestPool,
    resource_inventory_requests: IndependentRequestPool,
    archive_snapshot_requests: IndependentRequestPool,
    archive_previews: IndependentRequestPool,
    worktree_removals: IndependentRequestPool,
    turn_checkpoints: CheckpointQueue,
    notification_polls: IndependentRequestPool,
    pull_request_lookups: IndependentRequestPool,
    upstream_fetches: IndependentRequestPool,
    provider_usage: IndependentRequestPool,
    usage_history: IndependentRequestPool,
    provider_probes: IndependentRequestPool,
    provider_versions: IndependentRequestPool,
    provider_history_refreshes: IndependentRequestPool,
    slash_catalogs: IndependentRequestPool,
    evaluations: IndependentRequestPool,
    /// The runtime-controlled non-loopback listener, installed by `serve`
    /// once this dispatcher is shared so an exposure request arriving on
    /// any listener can rebind it.
    exposure: OnceLock<Arc<ExposureControl>>,
}

/// Whether an event belongs in the replay journal. Per-token deltas,
/// background-output chunks, and terminal frames are live-only volume — a
/// subscriber that missed them reconciles from the session snapshot, the
/// same contract local emitters already follow through
/// [`EventSink::send_ephemeral`].
fn wire_event_is_replayable(event: &WireDriverEvent) -> bool {
    match event.kind.as_str() {
        "textDelta" | "reasoningDelta" | "terminalOutput" | "terminalExited" | "terminalError"
        | "sandboxSetup" => false,
        "backgroundWork" => {
            event
                .payload
                .get("type")
                .and_then(serde_json::Value::as_str)
                != Some("outputDelta")
        }
        _ => true,
    }
}

impl Hub {
    fn event_sink(self: &Arc<Self>, session_id: Uuid, runtime_id: Uuid) -> EventSink {
        EventSink {
            session_id,
            runtime_id,
            hub: self.clone(),
            source_subscriber_id: u64::MAX,
        }
    }

    fn begin_runtime(&self, session_id: Uuid, runtime_id: Uuid) {
        let mut state = self.state.lock();
        if let Some(previous) = state.active_runtimes.get(&session_id).copied() {
            if previous == runtime_id {
                return;
            }
            // Start can race the old runtime's CloseSession. Tell its
            // clients to release their handles before switching routing;
            // an exit emitted by the old forwarder afterwards is stale.
            self.emit_locked(
                &mut state,
                session_id,
                previous,
                WireDriverEvent::new("processExited", serde_json::Value::Null),
                false,
            );
        }
        state.active_runtimes.insert(session_id, runtime_id);
        state.external_sessions.remove(&session_id);
        state.task_output.remove(&session_id);
        state.task_attention.remove(&session_id);
        state
            .next_sequences
            .retain(|(candidate, _), _| *candidate != session_id);
        state
            .journal
            .retain(|(candidate, _), _| *candidate != session_id);
    }

    fn end_runtime(&self, session_id: Uuid, runtime_id: Option<Uuid>) {
        let mut state = self.state.lock();
        let matches_active = runtime_id
            .is_none_or(|runtime_id| state.active_runtimes.get(&session_id) == Some(&runtime_id));
        if !matches_active {
            return;
        }
        state.active_runtimes.remove(&session_id);
        for subscriber in state.subscribers.values_mut() {
            if let Some(views) = &mut subscriber.task_views {
                views.remove(&session_id);
            }
        }
        state.external_sessions.remove(&session_id);
        state.task_output.remove(&session_id);
        state.task_attention.remove(&session_id);
        state
            .next_sequences
            .retain(|(candidate, _), _| *candidate != session_id);
        state
            .journal
            .retain(|(candidate, _), _| *candidate != session_id);
    }

    fn emit(&self, session_id: Uuid, runtime_id: Uuid, event: WireDriverEvent, replayable: bool) {
        let mut state = self.state.lock();
        self.emit_locked(&mut state, session_id, runtime_id, event, replayable);
    }

    fn emit_locked(
        &self,
        state: &mut HubState,
        session_id: Uuid,
        runtime_id: Uuid,
        event: WireDriverEvent,
        replayable: bool,
    ) {
        if state.active_runtimes.get(&session_id) != Some(&runtime_id) {
            return;
        }
        state
            .task_attention
            .entry(session_id)
            .or_default()
            .apply(&event);
        if event.kind == "backgroundWork" {
            state
                .task_output
                .entry(session_id)
                .or_default()
                .apply(&event);
        }
        let sequence = state
            .next_sequences
            .entry((session_id, runtime_id))
            .or_default();
        *sequence = sequence.saturating_add(1);
        let event = SequencedEvent {
            session_id,
            runtime_id,
            epoch: self.epoch,
            sequence: *sequence,
            event,
        };
        if replayable {
            let journal = state.journal.entry((session_id, runtime_id)).or_default();
            journal.push_back(SequencedEvent {
                session_id: event.session_id,
                runtime_id: event.runtime_id,
                epoch: event.epoch,
                sequence: event.sequence,
                event: crate::task_views::without_settlement_snapshot(&event.event),
            });
            while journal.len() > MAX_REPLAY_EVENTS_PER_SESSION {
                journal.pop_front();
            }
        }
        let message = ServerMessage::Event(event);
        if let Some(&owner) = state.terminal_owners.get(&session_id) {
            Self::deliver(state, owner, &message);
        } else {
            Self::broadcast(state, &message, None);
        }
    }

    /// `emit` narrowed to one subscriber: the event still takes a sequence
    /// on the session stream but skips the replay journal and reaches only
    /// `subscriber_id` — a client-bound intent must not replay into other
    /// clients on resubscribe. Returns false when the runtime check or the
    /// subscriber lookup fails, so callers can fall back to `emit`.
    fn emit_to(
        &self,
        session_id: Uuid,
        runtime_id: Uuid,
        event: WireDriverEvent,
        subscriber_id: u64,
    ) -> bool {
        let mut state = self.state.lock();
        if state.active_runtimes.get(&session_id) != Some(&runtime_id)
            || !state.subscribers.contains_key(&subscriber_id)
        {
            return false;
        }
        let sequence = state
            .next_sequences
            .entry((session_id, runtime_id))
            .or_default();
        *sequence = sequence.saturating_add(1);
        let event = SequencedEvent {
            session_id,
            runtime_id,
            epoch: self.epoch,
            sequence: *sequence,
            event,
        };
        Self::deliver(&mut state, subscriber_id, &ServerMessage::Event(event));
        true
    }

    /// Deliver `message` to one subscriber only, kicking it if its bounded
    /// queue is full — the same policy `broadcast` applies per subscriber.
    fn deliver(state: &mut HubState, subscriber_id: u64, message: &ServerMessage) {
        let Some(subscriber) = state.subscribers.get(&subscriber_id) else {
            return;
        };
        if !subscriber.accepts(message) {
            return;
        }
        let overwhelmed = subscriber.messages.len() >= MAX_QUEUED_MESSAGES_PER_SUBSCRIBER
            || subscriber.messages.try_send(message.clone()).is_err();
        if overwhelmed {
            let kicked = subscriber.kicked.clone();
            state.subscribers.remove(&subscriber_id);
            state
                .terminal_owners
                .retain(|_, owner| *owner != subscriber_id);
            let _ = kicked.try_send(());
        }
    }

    /// Restrict a terminal channel's events to `subscriber` and first push it
    /// the PTY's retained output tail, so a reconnected client repaints its
    /// screen instead of resuming mid-stream.
    fn claim_terminal(
        &self,
        session_id: Uuid,
        runtime_id: Uuid,
        subscriber_id: u64,
        tail: Vec<u8>,
    ) {
        let mut state = self.state.lock();
        state.terminal_owners.insert(session_id, subscriber_id);
        if tail.is_empty() {
            return;
        }
        let sequence = state
            .next_sequences
            .entry((session_id, runtime_id))
            .or_default();
        *sequence = sequence.saturating_add(1);
        let event = SequencedEvent {
            session_id,
            runtime_id,
            epoch: self.epoch,
            sequence: *sequence,
            event: WireDriverEvent::new(
                "terminalOutput",
                serde_json::json!({
                    "data": base64::engine::general_purpose::STANDARD.encode(tail)
                }),
            ),
        };
        Self::deliver(&mut state, subscriber_id, &ServerMessage::Event(event));
    }

    fn release_terminal(&self, session_id: Uuid) {
        self.state.lock().terminal_owners.remove(&session_id);
    }

    fn terminal_owner(&self, session_id: Uuid) -> Option<u64> {
        self.state.lock().terminal_owners.get(&session_id).copied()
    }

    fn subscribe(&self, resume_from: &[ReplayCursor], subscriber: Subscriber) -> u64 {
        let mut state = self.state.lock();
        let id = state.next_subscriber_id;
        state.next_subscriber_id = state.next_subscriber_id.saturating_add(1);
        // The subscriber is registered before replay so an oversized journal
        // can only truncate the replay, never leave a live connection without
        // events. Replay runs under the hub lock so no live event can
        // interleave with the journal catch-up, and pushes into the bounded
        // queue are non-blocking. Dropping the oldest replayed events matches
        // the journal's own rollover semantics; clients reconcile any gap
        // from session state.
        let messages = subscriber.messages.clone();
        let session_filter = subscriber.session_filter;
        state.subscribers.insert(id, subscriber);
        for (&(session_id, runtime_id), events) in &state.journal {
            if session_filter.is_some_and(|filter| filter != session_id) {
                continue;
            }
            let sequence = resume_from
                .iter()
                .find(|cursor| {
                    cursor.session_id == session_id
                        && cursor.runtime_id == runtime_id
                        && cursor.epoch == self.epoch
                })
                .map(|cursor| cursor.sequence)
                .unwrap_or_default();
            for event in events.iter().filter(|event| event.sequence > sequence) {
                if messages.len() >= MAX_QUEUED_MESSAGES_PER_SUBSCRIBER
                    || messages
                        .try_send(ServerMessage::Event(event.clone()))
                        .is_err()
                {
                    return id;
                }
            }
        }
        id
    }

    fn unsubscribe(&self, subscriber_id: u64) {
        let mut state = self.state.lock();
        state.subscribers.remove(&subscriber_id);
        state
            .terminal_owners
            .retain(|_, owner| *owner != subscriber_id);
    }

    /// Sends `message` to every subscriber except `skip`, dropping any whose
    /// bounded queue is full. Buffering a stalled client at the daemon's
    /// event rate is how resident memory grew without bound; a dropped
    /// subscriber's connection observes the kick, closes, and reconnects with
    /// replay cursors, so no event stream is lost permanently.
    fn broadcast(state: &mut HubState, message: &ServerMessage, skip: Option<u64>) {
        let mut overwhelmed = Vec::new();
        let external = matches!(message, ServerMessage::Event(event) if state.external_sessions.contains(&event.session_id));
        for (&subscriber_id, subscriber) in &state.subscribers {
            if Some(subscriber_id) == skip
                || (!subscriber.accepts(message)
                    && !(external && subscriber.session_filter.is_none()))
            {
                continue;
            }
            let message = match message {
                ServerMessage::Event(event)
                    if !external
                        && event.event.kind == "backgroundWork"
                        && subscriber.task_views.as_ref().is_some_and(|views| {
                            !views
                                .get(&event.session_id)
                                .is_some_and(|(_, detail, _)| *detail)
                        }) =>
                {
                    let mut event = event.clone();
                    event.event = crate::task_views::without_output(event.event);
                    ServerMessage::Event(event)
                }
                // Compact views receive the compact row live; the viewer
                // range-reads any field it expands from the daemon.
                ServerMessage::Event(event)
                    if !external
                        && matches!(event.event.kind.as_str(), "activity" | "richActivity")
                        && subscriber.task_views.as_ref().is_some_and(|views| {
                            views
                                .get(&event.session_id)
                                .is_some_and(|(_, detail, payloads)| {
                                    *detail
                                        && *payloads
                                            == waku_protocol::transcript::TaskViewPayloadInterest::Compact
                                })
                        }) =>
                {
                    let mut event = event.clone();
                    event.event = crate::task_views::without_activity_payloads(event.event);
                    ServerMessage::Event(event)
                }
                ServerMessage::Event(event)
                    if event.event.payload.get("taskSnapshot").is_some()
                        && !subscriber
                            .task_views
                            .as_ref()
                            .and_then(|views| views.get(&event.session_id))
                            .is_some_and(|(_, detail, _)| !detail) =>
                {
                    ServerMessage::Event(SequencedEvent {
                        session_id: event.session_id,
                        runtime_id: event.runtime_id,
                        epoch: event.epoch,
                        sequence: event.sequence,
                        event: crate::task_views::without_settlement_snapshot(&event.event),
                    })
                }
                _ => message.clone(),
            };
            if subscriber.messages.len() >= MAX_QUEUED_MESSAGES_PER_SUBSCRIBER
                || subscriber.messages.try_send(message).is_err()
            {
                overwhelmed.push((subscriber_id, subscriber.kicked.clone()));
            }
        }
        for (subscriber_id, kicked) in overwhelmed {
            state.subscribers.remove(&subscriber_id);
            state
                .terminal_owners
                .retain(|_, owner| *owner != subscriber_id);
            let _ = kicked.try_send(());
        }
    }

    fn task_state_changed(&self, source_subscriber_id: u64) {
        let mut state = self.state.lock();
        Self::broadcast_task_state_changed(&mut state, source_subscriber_id);
    }

    fn replace_task_catalog(&self, projects: &[Project], sessions: &[AgentSession]) {
        let mut state = self.state.lock();
        state.catalog_projects = projects
            .iter()
            .map(|project| (project.id, ProjectCatalogEntry::from(project)))
            .collect();
        state.catalog_sessions = sessions
            .iter()
            .map(|session| (session.id, SessionCatalogEntry::from(session)))
            .collect();
    }

    fn task_state_saved(
        &self,
        source_subscriber_id: u64,
        projects: &[Project],
        sessions: &[AgentSession],
    ) {
        let mut state = self.state.lock();
        let mut changed = false;
        for project in projects {
            let next = ProjectCatalogEntry::from(project);
            changed |= state
                .catalog_projects
                .insert(project.id, next.clone())
                .is_none_or(|previous| previous != next);
        }
        for session in sessions {
            let next = SessionCatalogEntry::from(session);
            changed |= state
                .catalog_sessions
                .insert(session.id, next.clone())
                .is_none_or(|previous| previous != next);
        }
        if changed {
            Self::broadcast_task_state_changed(&mut state, source_subscriber_id);
        }
    }

    fn task_project_removed(&self, source_subscriber_id: u64, project_id: Uuid) {
        let mut state = self.state.lock();
        let removed_project = state.catalog_projects.remove(&project_id).is_some();
        let session_count = state.catalog_sessions.len();
        state
            .catalog_sessions
            .retain(|_, session| session.project_id != project_id);
        if removed_project || state.catalog_sessions.len() != session_count {
            Self::broadcast_task_state_changed(&mut state, source_subscriber_id);
        }
    }

    fn broadcast_task_state_changed(state: &mut HubState, source_subscriber_id: u64) {
        state.task_state_revision = state.task_state_revision.saturating_add(1);
        let message = ServerMessage::TaskStateChanged {
            revision: state.task_state_revision,
        };
        Self::broadcast(state, &message, Some(source_subscriber_id));
    }

    fn settings_changed(&self, settings: waku_protocol::DaemonSettings, source_subscriber_id: u64) {
        let mut state = self.state.lock();
        Self::broadcast(
            &mut state,
            &ServerMessage::SettingsChanged { settings },
            Some(source_subscriber_id),
        );
    }

    /// The friends document changed outside any request — an incoming
    /// friend request, an offer, a finished transfer. Broadcast to every
    /// subscriber; there is no initiator to skip.
    fn friends_changed(&self, state: waku_protocol::friends::FriendsState) {
        let mut hub_state = self.state.lock();
        Self::broadcast(
            &mut hub_state,
            &ServerMessage::FriendsChanged { state },
            None,
        );
    }

    /// A `boss speak` request: broadcast to every connected client except
    /// the caller's own connection, applying `broadcast`'s kick policy to
    /// stalled queues. Returns how many subscribers accepted the request —
    /// a `speak` reporting zero reached no client that could voice it.
    fn broadcast_speech(&self, request_id: Uuid, parts: Vec<String>, skip: Option<u64>) -> usize {
        let mut state = self.state.lock();
        let message = ServerMessage::BossSpeechRequested { request_id, parts };
        let mut delivered = 0;
        let mut overwhelmed = Vec::new();
        for (&subscriber_id, subscriber) in &state.subscribers {
            if Some(subscriber_id) == skip || !subscriber.accepts(&message) {
                continue;
            }
            if subscriber.messages.len() >= MAX_QUEUED_MESSAGES_PER_SUBSCRIBER
                || subscriber.messages.try_send(message.clone()).is_err()
            {
                overwhelmed.push((subscriber_id, subscriber.kicked.clone()));
            } else {
                delivered += 1;
            }
        }
        for (subscriber_id, kicked) in overwhelmed {
            state.subscribers.remove(&subscriber_id);
            state
                .terminal_owners
                .retain(|_, owner| *owner != subscriber_id);
            let _ = kicked.try_send(());
        }
        delivered
    }

    fn broadcast_boss_browse(
        &self,
        request_id: Uuid,
        session_id: Uuid,
        url: String,
        title: Option<String>,
        skip: Option<u64>,
    ) {
        let mut state = self.state.lock();
        let message = ServerMessage::BossBrowseRequested {
            request_id,
            session_id,
            url,
            title,
        };
        Self::broadcast(&mut state, &message, skip);
    }

    /// The pairing document changed outside any request — a pair request
    /// arrived, resolved, or a paired client was revoked.
    fn pairing_changed(&self, state: waku_protocol::pairing::PairingState) {
        let mut hub_state = self.state.lock();
        Self::broadcast(
            &mut hub_state,
            &ServerMessage::PairingChanged { state },
            None,
        );
    }

    /// The automations document changed outside any request — the scheduler
    /// recorded a run transition, or another client edited a definition.
    /// Broadcast to every subscriber; there is no initiator to skip.
    fn automations_changed(&self, state: waku_protocol::automations::AutomationsState) {
        let mut hub_state = self.state.lock();
        Self::broadcast(
            &mut hub_state,
            &ServerMessage::AutomationsChanged { state },
            None,
        );
    }

    /// QA review state moved for `origin_url` — a local approve/reject/
    /// promote, or a friend's ref notice. Review surfaces re-read their
    /// queue rather than trusting this hint's payload.
    fn review_changed(&self, origin_url: String) {
        let mut hub_state = self.state.lock();
        Self::broadcast(
            &mut hub_state,
            &ServerMessage::ReviewChanged { origin_url },
            None,
        );
    }

    /// A filtered subscription to one session's events, for the share
    /// layer pumping a friend's watch stream. Dropping the returned
    /// stream unsubscribes.
    fn session_stream(
        self: &Arc<Self>,
        session_id: Uuid,
        resume: Option<ReplayCursor>,
    ) -> SessionStream {
        let (messages, events) = bounded(MAX_QUEUED_MESSAGES_PER_SUBSCRIBER);
        let (subscriber, kicked) = Subscriber::for_session(messages, session_id);
        let resume_from: Vec<ReplayCursor> = resume.into_iter().collect();
        let subscriber_id = self.subscribe(&resume_from, subscriber);
        SessionStream {
            events,
            kicked,
            hub: Arc::downgrade(self),
            subscriber_id,
        }
    }

    /// Push an event arriving from a friend's daemon. Ids, epoch, and
    /// sequence are the sharer's and stay verbatim so a viewer resuming
    /// after a reconnect passes a cursor the sharer's journal understands.
    fn emit_external(&self, event: SequencedEvent) {
        let mut state = self.state.lock();
        state.external_sessions.insert(event.session_id);
        if state.active_runtimes.get(&event.session_id) != Some(&event.runtime_id) {
            // A runtime boundary on the sharer's side starts a fresh
            // journal here, same as `begin_runtime` for local runtimes.
            state
                .active_runtimes
                .insert(event.session_id, event.runtime_id);
            state
                .next_sequences
                .retain(|(session, _), _| *session != event.session_id);
            state
                .journal
                .retain(|(session, _), _| *session != event.session_id);
        }
        if wire_event_is_replayable(&event.event) {
            let journal = state
                .journal
                .entry((event.session_id, event.runtime_id))
                .or_default();
            journal.push_back(event.clone());
            while journal.len() > MAX_REPLAY_EVENTS_PER_SESSION {
                journal.pop_front();
            }
        }
        Self::broadcast(&mut state, &ServerMessage::Event(event), None);
    }

    /// A watched friend session's stream ended — clear its runtime and
    /// tell clients whether the friend revoked sharing or just went away.
    fn friend_session_closed(&self, session_id: Uuid, revoked: bool) {
        self.end_runtime(session_id, None);
        let mut state = self.state.lock();
        Self::broadcast(
            &mut state,
            &ServerMessage::FriendSessionClosed {
                session_id,
                revoked,
            },
            None,
        );
    }

    fn cached_response(&self, request_id: Uuid) -> Option<ResponseOutcome> {
        self.state
            .lock()
            .responses
            .iter()
            .rev()
            .find_map(|(cached_id, outcome, _)| (*cached_id == request_id).then(|| outcome.clone()))
    }

    fn cache_response(&self, request_id: Uuid, outcome: ResponseOutcome) {
        // File bytes are bulk data that clients read once; caching a copy per
        // request would duplicate every open file in daemon memory, and the
        // request is cheap to re-run if it is ever retried.
        if matches!(
            &outcome,
            ResponseOutcome::Ok {
                payload: ResponsePayload::BlobData { .. }
            }
        ) {
            return;
        }
        // Outcomes carry serde payloads whose in-memory size tracks their
        // serialized form closely enough for a cache budget.
        let bytes = serde_json::to_string(&outcome)
            .map(|serialized| serialized.len())
            .unwrap_or(0);
        let mut state = self.state.lock();
        state.cached_response_bytes = state.cached_response_bytes.saturating_add(bytes);
        state.responses.push_back((request_id, outcome, bytes));
        while state.responses.len() > MAX_CACHED_RESPONSES
            || state.cached_response_bytes > MAX_CACHED_RESPONSE_BYTES
        {
            if let Some((_, _, evicted_bytes)) = state.responses.pop_front() {
                state.cached_response_bytes =
                    state.cached_response_bytes.saturating_sub(evicted_bytes);
            }
        }
    }
}

impl RequestDispatcher {
    fn new(backend: Arc<dyn Backend>, hub: Arc<Hub>) -> Self {
        let (task_save_requests, task_registration_requests) = IndependentRequestPool::task_saves();
        Self {
            backend,
            hub,
            runtime_mailboxes: Arc::new(Mutex::new(HashMap::new())),
            runtime_queued_bytes: Arc::new(AtomicUsize::new(0)),
            computer_use_mailboxes: Arc::new(Mutex::new(HashMap::new())),
            heavy_requests: IndependentRequestPool::new(
                "heavy",
                HEAVY_REQUEST_WORKERS,
                HEAVY_REQUEST_QUEUE,
            ),
            checkpoint_starts: CheckpointQueue::new("checkpoint-start", HEAVY_REQUEST_WORKERS),
            control_requests: IndependentRequestPool::new(
                "control",
                CONTROL_REQUEST_WORKERS,
                CONTROL_REQUEST_QUEUE,
            ),
            long_control_requests: IndependentRequestPool::new(
                "long-control",
                LONG_CONTROL_REQUEST_WORKERS,
                LONG_CONTROL_REQUEST_QUEUE,
            ),
            health_requests: IndependentRequestPool::new(
                "health",
                HEALTH_REQUEST_WORKERS,
                HEALTH_REQUEST_QUEUE,
            ),
            navigation_requests: IndependentRequestPool::new(
                "navigation",
                NAVIGATION_REQUEST_WORKERS,
                NAVIGATION_REQUEST_QUEUE,
            ),
            // Concurrent landing status polls can hold workers while
            // looking up a shared queue or returning a large result.
            landing_controls: IndependentRequestPool::lazy(
                "landing-control",
                LANDING_CONTROL_WORKERS,
                LANDING_CONTROL_QUEUE,
            ),
            file_tree_requests: IndependentRequestPool::new(
                "file-tree",
                FILE_TREE_REQUEST_WORKERS,
                FILE_TREE_REQUEST_QUEUE,
            ),
            task_save_requests,
            task_registration_requests,
            resource_requests: IndependentRequestPool::new(
                "resource",
                RESOURCE_REQUEST_WORKERS,
                RESOURCE_REQUEST_QUEUE,
            ),
            // Keep cleanup admissible while regular resource jobs are busy.
            // Both pools still transact through the host lock.
            resource_cleanup_requests: IndependentRequestPool::new(
                "resource-cleanup",
                1,
                RESOURCE_CLEANUP_REQUEST_QUEUE,
            ),
            // Full status and fresh device claims can wait for host inventory.
            // Lease operations do not need that observation.
            resource_inventory_requests: IndependentRequestPool::lazy(
                "resource-inventory",
                1,
                RESOURCE_INVENTORY_QUEUE,
            ),
            // Bulk archive captures can walk and hash entire worktrees. Keep
            // their backlog out of the queue used for interactive Git work.
            archive_snapshot_requests: IndependentRequestPool::lazy(
                "archive-snapshot",
                ARCHIVE_SNAPSHOT_WORKERS,
                ARCHIVE_SNAPSHOT_QUEUE,
            ),
            archive_previews: IndependentRequestPool::lazy(
                "archive-preview",
                ARCHIVE_PREVIEW_WORKERS,
                ARCHIVE_PREVIEW_QUEUE,
            ),
            worktree_removals: IndependentRequestPool::lazy(
                "worktree-removal",
                WORKTREE_REMOVAL_WORKERS,
                WORKTREE_REMOVAL_QUEUE,
            ),
            // Completed turns can hash a whole worktree while another prompt
            // waits for its own turn-start checkpoint.
            turn_checkpoints: CheckpointQueue::new("turn-checkpoint", TURN_CHECKPOINT_WORKERS),
            notification_polls: IndependentRequestPool::lazy(
                "notification-poll",
                NOTIFICATION_POLL_WORKERS,
                NOTIFICATION_POLL_QUEUE,
            ),
            // Sidebar polling waits on GitHub. Keep that wait out of the
            // capacity shared by interactive workspace operations.
            pull_request_lookups: IndependentRequestPool::lazy(
                "pull-request-lookup",
                PULL_REQUEST_LOOKUP_WORKERS,
                PULL_REQUEST_LOOKUP_QUEUE,
            ),
            project_file_indexes: IndependentRequestPool::lazy(
                "project-file-index",
                PROJECT_FILE_INDEX_WORKERS,
                PROJECT_FILE_INDEX_QUEUE,
            ),
            upstream_fetches: IndependentRequestPool::lazy(
                "upstream-fetch",
                UPSTREAM_FETCH_WORKERS,
                UPSTREAM_FETCH_QUEUE,
            ),
            // History loads pricing and scans transcripts before replying.
            usage_history: IndependentRequestPool::lazy(
                "usage-history",
                USAGE_HISTORY_WORKERS,
                USAGE_HISTORY_QUEUE,
            ),
            // A usage refresh can wait on a provider even when no task is active.
            provider_usage: IndependentRequestPool::lazy(
                "provider-usage",
                PROVIDER_USAGE_WORKERS,
                PROVIDER_USAGE_QUEUE,
            ),
            provider_probes: IndependentRequestPool::lazy(
                "provider-probe",
                PROVIDER_PROBE_WORKERS,
                PROVIDER_PROBE_QUEUE,
            ),
            provider_versions: IndependentRequestPool::lazy(
                "provider-version",
                PROVIDER_VERSION_WORKERS,
                PROVIDER_VERSION_QUEUE,
            ),
            provider_history_refreshes: IndependentRequestPool::lazy(
                "provider-history",
                PROVIDER_HISTORY_WORKERS,
                PROVIDER_HISTORY_QUEUE,
            ),
            slash_catalogs: IndependentRequestPool::lazy(
                "slash-catalog",
                SLASH_CATALOG_WORKERS,
                SLASH_CATALOG_QUEUE,
            ),
            evaluations: IndependentRequestPool::lazy(
                "evaluation",
                EVALUATION_WORKERS,
                EVALUATION_QUEUE,
            ),
            // A cold model check reads and hashes the model from disk.
            whistle_status_requests: IndependentRequestPool::lazy(
                "whistle-status",
                1,
                WHISTLE_STATUS_QUEUE,
            ),
            exposure: OnceLock::new(),
        }
    }

    /// Apply a requested exposure state. `None` closes the exposed listener;
    /// `Some` opens or rebinds it — a failed bind leaves the running
    /// listener untouched.
    fn set_daemon_exposure(
        &self,
        exposure: Option<DaemonExposure>,
    ) -> anyhow::Result<ResponsePayload> {
        self.exposure
            .get()
            .context("this daemon's listener cannot change at runtime")?
            .set(exposure)
    }

    fn authenticate_agent(&self, token: &str) -> Option<Uuid> {
        self.backend.authenticate_agent(token)
    }

    fn authenticate_paired(&self, token: &str) -> bool {
        self.backend.authenticate_paired(token)
    }

    fn request_pair(&self, device_name: &str) -> waku_base::pairing::PairReply {
        self.backend.request_pair(device_name, "ws")
    }

    fn trigger_automation_webhook(
        &self,
        automation_id: Uuid,
        key: &str,
    ) -> anyhow::Result<Option<waku_protocol::automations::AutomationRun>> {
        self.backend.trigger_automation_webhook(automation_id, key)
    }

    #[cfg(test)]
    fn dispatch(
        &self,
        request: Request,
        outgoing: Sender<ServerMessage>,
        source_subscriber_id: u64,
        agent: Option<Uuid>,
    ) {
        let _ = self.dispatch_inner(
            request,
            RequestReplies::detached(outgoing),
            source_subscriber_id,
            agent,
            None,
            0,
        );
    }

    fn dispatch_from_connection(
        &self,
        request: Request,
        outgoing: RequestReplies,
        source_subscriber_id: u64,
        agent: Option<Uuid>,
        state: &mut ConnectionDispatchState,
        encoded_bytes: usize,
    ) -> bool {
        self.dispatch_inner(
            request,
            outgoing,
            source_subscriber_id,
            agent,
            Some(state),
            encoded_bytes,
        )
    }

    fn dispatch_inner(
        &self,
        request: Request,
        outgoing: RequestReplies,
        source_subscriber_id: u64,
        agent: Option<Uuid>,
        connection_state: Option<&mut ConnectionDispatchState>,
        encoded_bytes: usize,
    ) -> bool {
        if matches!(
            request.command,
            Command::AgentComputerUse { .. }
                | Command::AgentComputerUseRun { .. }
                | Command::AgentComputerUseReset
        ) {
            self.dispatch_computer_use(request, outgoing, source_subscriber_id, agent);
            true
        } else if command_targets_runtime(&request.command) {
            self.dispatch_runtime(request, outgoing, source_subscriber_id, agent, encoded_bytes)
        } else {
            self.dispatch_independent(
                request,
                outgoing,
                source_subscriber_id,
                agent,
                connection_state,
                encoded_bytes,
            )
        }
    }

    fn dispatch_computer_use(
        &self,
        request: Request,
        outgoing: RequestReplies,
        source_subscriber_id: u64,
        agent: Option<Uuid>,
    ) {
        let task = agent.unwrap_or(request.session_id);
        let request_id = request.request_id;
        let session_id = request.session_id;
        let failed_outgoing = outgoing.clone();
        let mut dispatched = DispatchedRequest {
            request,
            outgoing,
            source_subscriber_id,
            agent,
            signalled_operation: None,
            queued_bytes: None,
        };
        let mut mailboxes = self.computer_use_mailboxes.lock();
        if let Some(mailbox) = mailboxes.get(&task) {
            match mailbox.sender.try_send(dispatched) {
                Ok(()) => return,
                Err(crossbeam_channel::TrySendError::Full(_)) => {
                    drop(mailboxes);
                    send_dispatch_error(request_id, session_id, failed_outgoing, &self.hub,
                        "computer-use queue is full; this call did not run. Wait for the current call before retrying".into());
                    return;
                }
                Err(crossbeam_channel::TrySendError::Disconnected(request)) => {
                    // A failed worker must not strand this task on a dead queue.
                    dispatched = request;
                    mailboxes.remove(&task);
                }
            }
        }
        let mailbox_id = Uuid::new_v4();
        let (sender, requests) = bounded(8);
        let _ = sender.try_send(dispatched);
        mailboxes.insert(
            task,
            RuntimeMailbox {
                id: mailbox_id,
                sender,
                runtime: None,
            },
        );
        let registry = Arc::downgrade(&self.computer_use_mailboxes);
        let backend = self.backend.clone();
        let hub = self.hub.clone();
        if let Err(error) = std::thread::Builder::new()
            .name(format!("goddard-computer-use-{task}"))
            .spawn(move || {
                while let Some(dispatched) =
                    take_queued_request_or_retire(task, mailbox_id, &requests, &registry)
                {
                    handle_request(
                        dispatched.request,
                        dispatched.outgoing,
                        dispatched.source_subscriber_id,
                        dispatched.agent,
                        backend.clone(),
                        hub.clone(),
                    );
                }
            })
        {
            mailboxes.remove(&task);
            drop(mailboxes);
            send_dispatch_error(
                request_id,
                session_id,
                failed_outgoing,
                &self.hub,
                format!("could not start computer-use worker: {error}"),
            );
        }
    }

    fn dispatch_independent(
        &self,
        request: Request,
        outgoing: RequestReplies,
        source_subscriber_id: u64,
        agent: Option<Uuid>,
        mut connection_state: Option<&mut ConnectionDispatchState>,
        encoded_bytes: usize,
    ) -> bool {
        let backend = self.backend.clone();
        let hub = self.hub.clone();
        let failed_request_id = request.request_id;
        let failed_session_id = request.session_id;
        let failed_outgoing = outgoing.clone();
        let checkpoint_queue = match &request.command {
            Command::Workspace {
                operation: WorkspaceOperation::CaptureTurnStart { .. },
            } => Some(&self.checkpoint_starts),
            Command::Workspace {
                operation: WorkspaceOperation::CaptureTurn { .. },
            } => Some(&self.turn_checkpoints),
            _ => None,
        };
        if let Some(queue) = checkpoint_queue.filter(|_| agent.is_none()) {
            return match queue.submit(
                self,
                request,
                outgoing,
                source_subscriber_id,
                encoded_bytes,
            ) {
                Ok(()) => true,
                Err(error) => {
                    if let Some(state) = connection_state {
                        state.queue_error(failed_request_id, failed_session_id, &hub, error)
                    } else {
                        if let Some(response) =
                            dispatch_error_message(failed_request_id, failed_session_id, &hub, error)
                        {
                            failed_outgoing.send(response);
                        }
                        true
                    }
                }
            };
        }
        // An ask parks until the user answers — minutes, not subprocess
        // time — and spawns nothing itself, so no bounded worker may hold
        // it. `finalizePlan` parks on the same kind of user answer — the
        // plan-approval card. The backend already refuses a second parked
        // request per task, which bounds these threads on its own.
        if matches!(
            request.command,
            Command::AgentAsk { .. }
                | Command::Boss {
                    operation: waku_protocol::boss::BossOperation::FinalizePlan { .. }
                }
        ) {
            if let Err(error) = std::thread::Builder::new()
                .name("goddard-daemon-ask".into())
                .spawn(move || {
                    handle_request(request, outgoing, source_subscriber_id, agent, backend, hub);
                })
            {
                send_dispatch_error(
                    failed_request_id,
                    failed_session_id,
                    failed_outgoing,
                    &self.hub,
                    format!("could not start ask worker: {error}"),
                );
            }
            return true;
        }
        // Compatibility RPCs await the queue's bounded executor. Park a
        // bounded number outside the heavy pool, leaving admission/control
        // responsive even when many worktrees submit simultaneously.
        if matches!(
            request.command,
            Command::AgentLand { .. }
                | Command::AgentMergeSubmit
                | Command::Workspace {
                    operation: WorkspaceOperation::Land { .. }
                }
        ) {
            if PARKED_LANDINGS
                .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                    (count < 64).then_some(count + 1)
                })
                .is_err()
            {
                send_dispatch_error(
                    failed_request_id,
                    failed_session_id,
                    failed_outgoing,
                    &self.hub,
                    "too many synchronous landing waiters; retry shortly".into(),
                );
                return true;
            }
            if let Err(error) = std::thread::Builder::new()
                .name("landing-wait".into())
                .spawn(move || {
                    let _parked = ParkedLanding;
                    handle_request(request, outgoing, source_subscriber_id, agent, backend, hub);
                })
            {
                PARKED_LANDINGS.fetch_sub(1, Ordering::AcqRel);
                send_dispatch_error(
                    failed_request_id,
                    failed_session_id,
                    failed_outgoing,
                    &self.hub,
                    format!("could not wait for landing: {error}"),
                );
            }
            return true;
        }
        let pool_kind = if is_landing_control(&request.command) {
            RequestPoolKind::LandingControl
        } else if is_navigation_request(&request.command) {
            RequestPoolKind::Navigation
        } else if matches!(
            &request.command,
            Command::Workspace {
                operation: WorkspaceOperation::CaptureRef { git_ref, .. }
                    | WorkspaceOperation::CaptureCommittedRef { git_ref, .. }
            } if waku_protocol::checkpoint::is_archive_ref(git_ref)
        ) || matches!(
            &request.command,
            Command::Workspace {
                operation: WorkspaceOperation::InspectArchivePreview {
                    eligibility_only: true,
                    ..
                }
            }
        ) {
            // The dormant sweep checks eligibility before taking its snapshot.
            RequestPoolKind::ArchiveSnapshot
        } else if matches!(
            &request.command,
            Command::Workspace {
                operation: WorkspaceOperation::InspectArchivePreview {
                    eligibility_only: false,
                    ..
                }
            }
        ) {
            RequestPoolKind::ArchivePreview
        } else if matches!(
            &request.command,
            Command::Workspace {
                operation: WorkspaceOperation::RemoveWorktree { .. }
            }
        ) {
            RequestPoolKind::WorktreeRemoval
        } else if matches!(
            &request.command,
            Command::Workspace {
                operation: WorkspaceOperation::ListNotifications { .. }
            }
        ) {
            RequestPoolKind::NotificationPoll
        } else if matches!(
            &request.command,
            Command::Workspace {
                operation: WorkspaceOperation::ListPullRequests { .. }
            }
        ) {
            RequestPoolKind::PullRequestLookup
        } else if matches!(
            &request.command,
            Command::Workspace {
                operation: WorkspaceOperation::FetchUpstream { .. }
            }
        ) {
            RequestPoolKind::UpstreamFetch
        } else if matches!(
            &request.command,
            Command::Workspace {
                operation: WorkspaceOperation::ListProjectFiles { .. }
            }
        ) {
            RequestPoolKind::ProjectFileIndex
        } else if matches!(&request.command, Command::FetchPlanUsage { .. }) {
            RequestPoolKind::ProviderUsage
        } else if matches!(&request.command, Command::LoadUsageHistory { .. }) {
            RequestPoolKind::UsageHistory
        } else if matches!(
            &request.command,
            Command::ProbeProvider {
                discover_models: true,
                ..
            }
        ) {
            RequestPoolKind::ProviderProbe
        } else if matches!(
            &request.command,
            Command::ProbeProvider {
                probe_version: true,
                ..
            }
        ) {
            RequestPoolKind::ProviderVersion
        } else if matches!(&request.command, Command::RefreshSessionHistory { .. }) {
            RequestPoolKind::ProviderHistory
        } else if matches!(
            &request.command,
            Command::Workspace {
                operation: WorkspaceOperation::DiscoverSlashCommands { .. }
            }
        ) {
            RequestPoolKind::SlashCatalog
        } else if agent.is_none()
            && matches!(
                &request.command,
                Command::Workspace {
                    operation: WorkspaceOperation::ListTree { .. }
                }
            )
        {
            RequestPoolKind::FileTree
        } else if agent.is_none() && request.task_registration_id().is_some() {
            RequestPoolKind::TaskRegistration
        } else if matches!(
            &request.command,
            Command::SaveTaskState { .. }
                | Command::SetDesktopQueuedPrompt { .. }
                | Command::SaveLandingReceipt { .. }
        ) {
            RequestPoolKind::TaskSave
        } else if let Command::AgentResources { operation } = &request.command {
            if matches!(
                operation,
                ResourceOperation::Release { .. }
                    | ResourceOperation::Cancel { .. }
                    | ResourceOperation::Finish { .. }
            ) {
                RequestPoolKind::ResourceCleanup
            } else if matches!(operation, ResourceOperation::Status { .. })
                || operation.needs_fresh_inventory()
            {
                RequestPoolKind::ResourceInventory
            } else {
                RequestPoolKind::Resource
            }
        } else if matches!(
            &request.command,
            Command::Boss {
                operation: waku_protocol::boss::BossOperation::ResourceStatus
            }
        ) {
            RequestPoolKind::ResourceInventory
        } else if matches!(
            &request.command,
            Command::Boss {
                operation: waku_protocol::boss::BossOperation::ClearResourceLock { .. }
            }
        ) {
            RequestPoolKind::ResourceCleanup
        } else if is_long_control_wait(&request.command) {
            RequestPoolKind::LongControl
        } else if matches!(
            &request.command,
            Command::Evaluate { .. }
                | Command::Boss {
                    operation: waku_protocol::boss::BossOperation::RouteChatPrompt { .. }
                }
        ) {
            RequestPoolKind::Evaluation
        } else if is_subprocess_heavy(&request.command) {
            RequestPoolKind::Heavy
        } else if matches!(&request.command, Command::GetWhistleStatus) {
            RequestPoolKind::WhistleStatus
        } else if is_health_check(&request.command) {
            RequestPoolKind::Health
        } else {
            RequestPoolKind::Control
        };
        let pool = pool_kind.pool(self);
        let label = pool_job_label(&request.command);
        let job = PoolJob {
            label,
            run: Box::new(move || {
                let handled =
                    handle_request(request, outgoing, source_subscriber_id, agent, backend, hub);
                match handled.outcome {
                    ResponseOutcome::Ok { .. } => RequestTimingOutcome::Ok,
                    ResponseOutcome::Error { .. } => RequestTimingOutcome::Error,
                }
            }),
            submission: None,
            admitted: None,
        };
        if let Some(state) = connection_state.as_deref_mut() {
            return match state.submit_or_defer(
                pool_kind,
                pool,
                job,
                failed_request_id,
                failed_session_id,
                encoded_bytes,
            ) {
                Ok(()) => true,
                Err(error) => {
                    state.queue_error(failed_request_id, failed_session_id, &self.hub, error)
                }
            };
        }

        let error = match pool.submit(job) {
            Ok(()) => return true,
            Err(crossbeam_channel::SendTimeoutError::Timeout(_)) => {
                RpcError::admission_busy(pool_kind.busy_message())
            }
            Err(crossbeam_channel::SendTimeoutError::Disconnected(_)) => {
                RpcError::from(anyhow::anyhow!(pool_kind.unavailable_message()))
            }
        };
        if let Some(response) =
            dispatch_error_message(failed_request_id, failed_session_id, &self.hub, error)
        {
            failed_outgoing.send(response);
        }
        true
    }

    fn dispatch_runtime(
        &self,
        request: Request,
        outgoing: RequestReplies,
        source_subscriber_id: u64,
        agent: Option<Uuid>,
        encoded_bytes: usize,
    ) -> bool {
        let session_id = request.session_id;
        let failed_request_id = request.request_id;
        let failed_outgoing = outgoing.clone();
        let reserved_control = matches!(
            &request.command,
            Command::Cancel
                | Command::CancelComputerUse
                | Command::CloseSession
                | Command::CloseTerminal
                | Command::RemoveSession
        );
        let mut dispatched = DispatchedRequest {
            request,
            outgoing,
            source_subscriber_id,
            agent,
            signalled_operation: None,
            queued_bytes: None,
        };
        loop {
            let mut mailboxes = self.runtime_mailboxes.lock();
            if let Some(mailbox) = mailboxes.get(&session_id) {
                let state = mailbox
                    .runtime
                    .as_ref()
                    .expect("runtime mailboxes have cancellation and admission state");
                if !reserved_control {
                    if mailbox.sender.len() >= RUNTIME_REQUEST_QUEUE {
                        drop(mailboxes);
                        return self.reject_runtime_admission(dispatched);
                    }
                    dispatched.queued_bytes = RuntimeQueueBytes::reserve(
                        &state.queued_bytes,
                        &self.runtime_queued_bytes,
                        encoded_bytes,
                    );
                    if dispatched.queued_bytes.is_none() {
                        drop(mailboxes);
                        return self.reject_runtime_admission(dispatched);
                    }
                }
                // Signal only the captured owner, after the same credential
                // and completed-request checks used by execution. Keeping
                // this under the active gate prevents a late callback from
                // crossing into the next request. The Cancel itself remains
                // ordered, including persistence, terminal events and reply.
                if matches!(dispatched.request.command, Command::Cancel)
                    && dispatched.agent.is_none()
                    && (dispatched.request.request_id.is_nil()
                        || self
                            .hub
                            .cached_response(dispatched.request.request_id)
                            .is_none())
                    && let Some(active) = state.active.lock().as_ref()
                {
                    if active.signal(dispatched.request.runtime_id) {
                        dispatched.signalled_operation = Some(active.clone());
                    }
                }
                if reserved_control
                    && mailbox.sender.len() >= RUNTIME_REQUEST_QUEUE + RUNTIME_CONTROL_RESERVE
                {
                    drop(mailboxes);
                    return self.reject_runtime_admission(dispatched);
                }
                match mailbox.sender.send(dispatched) {
                    Ok(()) => return true,
                    Err(error) => {
                        dispatched = error.0;
                        drop(dispatched.queued_bytes.take());
                        mailboxes.remove(&session_id);
                        continue;
                    }
                }
            }

            let mailbox_id = Uuid::new_v4();
            // Admission under the registry lock bounds the FIFO. Keep its
            // allocation lazy so an idle runtime does not reserve the cap.
            let (sender, requests) = unbounded();
            let queued_bytes = Arc::default();
            if !reserved_control {
                dispatched.queued_bytes = RuntimeQueueBytes::reserve(
                    &queued_bytes,
                    &self.runtime_queued_bytes,
                    encoded_bytes,
                );
                if dispatched.queued_bytes.is_none() {
                    drop(mailboxes);
                    return self.reject_runtime_admission(dispatched);
                }
            }
            let active = Arc::new(Mutex::new(None));
            sender
                .send(dispatched)
                .expect("a new runtime mailbox still has its receiver");
            mailboxes.insert(
                session_id,
                RuntimeMailbox {
                    id: mailbox_id,
                    sender,
                    runtime: Some(RuntimeMailboxState {
                        active: active.clone(),
                        queued_bytes,
                    }),
                },
            );

            let backend = self.backend.clone();
            let hub = self.hub.clone();
            let mailbox_registry = Arc::downgrade(&self.runtime_mailboxes);
            let worker = std::thread::Builder::new()
                .name(format!("goddard-daemon-runtime-{session_id}"))
                .spawn(move || {
                    run_runtime_mailbox(
                        session_id,
                        mailbox_id,
                        requests,
                        mailbox_registry,
                        backend,
                        hub,
                        active,
                    );
                });
            if let Err(error) = worker {
                if mailboxes
                    .get(&session_id)
                    .is_some_and(|mailbox| mailbox.id == mailbox_id)
                {
                    mailboxes.remove(&session_id);
                }
                drop(mailboxes);
                send_dispatch_error(
                    failed_request_id,
                    session_id,
                    failed_outgoing,
                    &self.hub,
                    format!("could not start runtime worker: {error}"),
                );
            }
            return true;
        }
    }

    fn reject_runtime_admission(&self, dispatched: DispatchedRequest) -> bool {
        let request = dispatched.request;
        if request.request_id.is_nil() {
            let event = match request.command {
                // The next poll will reissue this read-only refresh.
                Command::RefreshBackgroundWork => return true,
                Command::WriteTerminal { .. }
                | Command::ResizeTerminal { .. }
                | Command::CloseTerminal => WireDriverEvent::new(
                    "terminalError",
                    serde_json::Value::String(RUNTIME_ADMISSION_FULL.into()),
                ),
                _ => WireDriverEvent::new(
                    "localizedNotice",
                    serde_json::json!({
                        "message": RUNTIME_ADMISSION_FULL,
                        "i18n": { "key": "errors.runtime_request_queue_full" }
                    }),
                ),
            };
            // Notify only the submitting client, without settling an active
            // provider turn or changing other subscribers' state.
            if self.hub.emit_to(
                request.session_id,
                request.runtime_id,
                event,
                dispatched.source_subscriber_id,
            ) {
                return true;
            }
        }
        let error = RpcError::admission_busy(RUNTIME_ADMISSION_FULL);
        if let Some(response) =
            dispatch_error_message(request.request_id, request.session_id, &self.hub, error)
        {
            dispatched.outgoing.send(response);
            true
        } else {
            // Legacy notifications cannot receive a correlated busy reply.
            // Close that connection so the failure is visible to the client.
            false
        }
    }
}

pub fn serve(
    listener: TcpListener,
    token: String,
    backend: Arc<dyn Backend>,
    shutdown: Arc<AtomicBool>,
    options: ServerOptions,
) -> anyhow::Result<()> {
    listener
        .set_nonblocking(true)
        .context("could not configure Goddard daemon listener")?;
    let hub = Arc::new(Hub::default());
    {
        let hub = hub.clone();
        backend.set_friends_sink(Arc::new(move |state| hub.friends_changed(state)));
    }
    {
        let hub = hub.clone();
        backend.set_pairing_sink(Arc::new(move |state| hub.pairing_changed(state)));
    }
    {
        let hub = hub.clone();
        backend.set_task_state_sink(Arc::new(move || hub.task_state_changed(u64::MAX)));
    }
    {
        let hub = hub.clone();
        backend.set_automations_sink(Arc::new(move |state| hub.automations_changed(state)));
    }
    backend.set_event_source(hub.event_sink(Uuid::nil(), Uuid::nil()));
    {
        let hub = hub.clone();
        backend.set_review_notifier(Arc::new(move |origin_url| hub.review_changed(origin_url)));
    }
    {
        let hub = hub.clone();
        backend.set_session_streamer(Arc::new(move |session_id, resume| {
            hub.session_stream(session_id, resume)
        }));
    }
    {
        let hub = hub.clone();
        backend.set_friend_session_sink(Arc::new(move |update| match update {
            FriendSessionUpdate::Event(event) => hub.emit_external(event),
            FriendSessionUpdate::Closed {
                session_id,
                revoked,
            } => hub.friend_session_closed(session_id, revoked),
        }));
    }
    let dispatcher = Arc::new(RequestDispatcher::new(backend.clone(), hub.clone()));
    let options = Arc::new(options);
    // A daemon reachable off-loopback advertises itself on the LAN and
    // wakes its share endpoint so iroh discovery can find it too. Held for
    // the server's lifetime; the registration drops with it.
    let _lan_advert = listener.local_addr().ok().and_then(|address| {
        if address.ip().is_loopback() {
            return None;
        }
        backend.kickstart_reachability();
        backend.lan_advertisement().and_then(|(name, instance_id)| {
            match waku_base::lan::LanAdvert::start(
                &name,
                &instance_id,
                address.port(),
                PROTOCOL_VERSION,
            ) {
                Ok(advert) => Some(advert),
                Err(error) => {
                    eprintln!("could not advertise the daemon on the LAN: {error:#}");
                    None
                }
            }
        })
    });
    let active_connections = Arc::new(AtomicUsize::new(0));
    // Installed before the first connection can arrive so an exposure
    // request on any listener can rebind the non-loopback socket.
    let _ = dispatcher.exposure.set(Arc::new(ExposureControl {
        dispatcher: Arc::downgrade(&dispatcher),
        hub: hub.clone(),
        backend: backend.clone(),
        server_shutdown: shutdown.clone(),
        base_options: (*options).clone(),
        active_connections: active_connections.clone(),
        active: Mutex::new(None),
    }));
    accept_loop(
        Arc::new(listener),
        token,
        dispatcher,
        hub,
        shutdown.clone(),
        shutdown,
        options,
        active_connections,
    )?;
    backend.shutdown();
    Ok(())
}

/// The runtime-controlled non-loopback listener. `serve` owns exactly one,
/// held by the dispatcher so a `setDaemonExposure` request on any listener
/// reaches it.
struct ExposureControl {
    dispatcher: Weak<RequestDispatcher>,
    hub: Arc<Hub>,
    backend: Arc<dyn Backend>,
    /// The daemon-wide stop: an exposed listener ends when it fires too.
    server_shutdown: Arc<AtomicBool>,
    /// `allow_shutdown` and `build_commit` inherit from the primary
    /// listener; origins and the token always come from the request.
    base_options: ServerOptions,
    /// The connection cap is shared with the primary listener.
    active_connections: Arc<AtomicUsize>,
    active: Mutex<Option<ExposedListener>>,
}

struct ExposedListener {
    config: DaemonExposure,
    port: u16,
    listener: Arc<TcpListener>,
    shutdown: Arc<AtomicBool>,
    _advert: Option<waku_base::lan::LanAdvert>,
    thread: std::thread::JoinHandle<()>,
}

impl ExposedListener {
    /// Flag the accept loop and its connections closed, then wait for the
    /// socket to drop — bounded by the nonblocking accept poll.
    fn stop(self) {
        self.shutdown.store(true, Ordering::Release);
        let _ = self.thread.join();
    }
}

impl ExposureControl {
    fn set(&self, exposure: Option<DaemonExposure>) -> anyhow::Result<ResponsePayload> {
        let exposure = exposure.map(DaemonExposure::validated).transpose()?;
        let mut active = self.active.lock();
        let Some(config) = exposure else {
            let previous = active.take();
            self.backend.note_exposed_port(None);
            drop(active);
            if let Some(previous) = previous {
                previous.stop();
            }
            return Ok(ResponsePayload::Exposure { port: None });
        };
        if let Some(current) = active.as_ref()
            && current.config == config
        {
            return Ok(ResponsePayload::Exposure {
                port: Some(current.port),
            });
        }
        let Some(dispatcher) = self.dispatcher.upgrade() else {
            bail!("the daemon server is shutting down");
        };
        // Reuse the bound socket when only credentials/origins change. A
        // second bind to the same port would fail while it is still active.
        // For a different port, bind first so failure preserves the old one.
        let (listener, reusing_port) = match active
            .as_ref()
            .filter(|current| current.port == config.port)
        {
            Some(current) => (Arc::clone(&current.listener), true),
            None => (
                Arc::new(
                    TcpListener::bind(("0.0.0.0", config.port)).with_context(|| {
                        format!("could not expose the daemon on port {}", config.port)
                    })?,
                ),
                false,
            ),
        };
        listener
            .set_nonblocking(true)
            .context("could not configure the exposed listener")?;
        let port = listener.local_addr()?.port();
        // Share the socket between threads instead of duplicating Winsock
        // handles. Stopping an old generation must not interfere with the
        // socket still used by its replacement's nonblocking accept loop.
        let accept_listener = Arc::clone(&listener);
        let shutdown = Arc::new(AtomicBool::new(false));
        // Reachable is exactly when LAN discovery matters: wake the share
        // endpoint and register `_waku._tcp` just like a startup bind.
        self.backend.kickstart_reachability();
        let advert = if reusing_port {
            None
        } else {
            self.backend
                .lan_advertisement()
                .and_then(|(name, instance_id)| {
                    match waku_base::lan::LanAdvert::start(
                        &name,
                        &instance_id,
                        port,
                        PROTOCOL_VERSION,
                    ) {
                        Ok(advert) => Some(advert),
                        Err(error) => {
                            eprintln!("could not advertise the daemon on the LAN: {error:#}");
                            None
                        }
                    }
                })
        };
        let options = Arc::new(ServerOptions {
            allowed_origins: config.allowed_origins.iter().cloned().collect(),
            ..self.base_options.clone()
        });
        let thread = {
            let token = config.token.clone();
            let hub = self.hub.clone();
            let listener_shutdown = shutdown.clone();
            let server_shutdown = self.server_shutdown.clone();
            let active_connections = self.active_connections.clone();
            std::thread::Builder::new()
                .name("goddard-daemon-exposed".into())
                .spawn(move || {
                    if let Err(error) = accept_loop(
                        accept_listener,
                        token,
                        dispatcher,
                        hub,
                        listener_shutdown,
                        server_shutdown,
                        options,
                        active_connections,
                    ) {
                        eprintln!("exposed daemon listener failed: {error:#}");
                    }
                })
                .context("could not start the exposed daemon listener")?
        };
        self.backend.note_exposed_port(Some(port));
        // Keep the existing LAN registration for the same endpoint; rotating
        // authentication does not change what discovery should advertise.
        let advert = if reusing_port {
            active.as_mut().and_then(|current| current._advert.take())
        } else {
            advert
        };
        let previous = active.replace(ExposedListener {
            config,
            port,
            listener,
            shutdown,
            _advert: advert,
            thread,
        });
        drop(active);
        if let Some(previous) = previous {
            previous.stop();
        }
        Ok(ResponsePayload::Exposure { port: Some(port) })
    }
}

/// One listener's accept loop. `shutdown` ends only this listener — the
/// exposed socket gets a flag of its own so unexposing does not bounce the
/// daemon — while `server_shutdown` ends everything.
fn accept_loop(
    listener: Arc<TcpListener>,
    token: String,
    dispatcher: Arc<RequestDispatcher>,
    hub: Arc<Hub>,
    shutdown: Arc<AtomicBool>,
    server_shutdown: Arc<AtomicBool>,
    options: Arc<ServerOptions>,
    active_connections: Arc<AtomicUsize>,
) -> anyhow::Result<()> {
    let mut last_descriptor_warning = None;
    while !shutdown.load(Ordering::Acquire) && !server_shutdown.load(Ordering::Acquire) {
        match accept_with_descriptor_recovery(
            || listener.accept(),
            &shutdown,
            &server_shutdown,
            &mut last_descriptor_warning,
        )? {
            Some((stream, _)) => {
                if active_connections
                    .try_update(Ordering::AcqRel, Ordering::Acquire, |active| {
                        (active < MAX_CONNECTIONS).then_some(active + 1)
                    })
                    .is_err()
                {
                    continue;
                }
                let connection_permit = ConnectionPermit(active_connections.clone());
                let token = token.clone();
                let dispatcher = dispatcher.clone();
                let hub = hub.clone();
                let shutdown = shutdown.clone();
                let server_shutdown = server_shutdown.clone();
                let options = options.clone();
                std::thread::Builder::new()
                    .name("goddard-daemon-connection".into())
                    .spawn(move || {
                        let _connection_permit = connection_permit;
                        if let Err(error) = handle_connection(
                            stream,
                            &token,
                            dispatcher,
                            hub,
                            shutdown,
                            server_shutdown,
                            &options,
                        ) {
                            eprintln!("goddard-daemon connection ended: {error:#}");
                        }
                    })
                    .context("could not start Goddard daemon connection thread")?;
            }
            None if !shutdown.load(Ordering::Acquire)
                && !server_shutdown.load(Ordering::Acquire) =>
            {
                std::thread::sleep(ACCEPT_POLL_INTERVAL);
            }
            None => break,
        }
    }
    // This listener's connections watch only its flag — make sure they end
    // when the loop exits for either reason.
    shutdown.store(true, Ordering::Release);
    Ok(())
}

fn accept_with_descriptor_recovery<T>(
    mut accept: impl FnMut() -> io::Result<T>,
    listener_shutdown: &AtomicBool,
    shutdown: &AtomicBool,
    last_warning: &mut Option<std::time::Instant>,
) -> io::Result<Option<T>> {
    while !listener_shutdown.load(Ordering::Acquire) && !shutdown.load(Ordering::Acquire) {
        match accept() {
            Ok(value) => return Ok(Some(value)),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(None),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if descriptor_exhaustion(&error) => {
                let should_log =
                    last_warning.is_none_or(|at| at.elapsed() >= DESCRIPTOR_WARNING_INTERVAL);
                if should_log {
                    eprintln!("goddard-daemon listener is out of file descriptors; retrying");
                    *last_warning = Some(std::time::Instant::now());
                }
                std::thread::sleep(DESCRIPTOR_RECOVERY_INTERVAL);
            }
            Err(error) => {
                return Err(io::Error::new(
                    error.kind(),
                    format!("Goddard daemon listener failed: {error}"),
                ));
            }
        }
    }
    Ok(None)
}

fn descriptor_exhaustion(error: &io::Error) -> bool {
    #[cfg(unix)]
    return matches!(
        error.raw_os_error(),
        Some(libc::EMFILE) | Some(libc::ENFILE)
    );
    #[cfg(not(unix))]
    {
        let _ = error;
        false
    }
}

/// Every exit from an authenticated transport releases its subscription,
/// including I/O errors propagated with `?` before the normal loop exit.
struct ConnectionSubscription<'a> {
    hub: &'a Hub,
    subscriber_id: u64,
}

impl Drop for ConnectionSubscription<'_> {
    fn drop(&mut self) {
        self.hub.unsubscribe(self.subscriber_id);
    }
}

struct IdleShutdownConnection {
    backend: Arc<dyn Backend>,
    owner: Uuid,
}

impl Drop for IdleShutdownConnection {
    fn drop(&mut self) {
        self.backend.disconnect_idle_shutdown(self.owner);
    }
}

fn handle_connection(
    stream: TcpStream,
    expected_token: &str,
    dispatcher: Arc<RequestDispatcher>,
    hub: Arc<Hub>,
    shutdown: Arc<AtomicBool>,
    server_shutdown: Arc<AtomicBool>,
    options: &ServerOptions,
) -> anyhow::Result<()> {
    // Accepted sockets can inherit the listener's nonblocking flag on some
    // platforms. The handshake is deliberately blocking; steady-state reads
    // get their bounded polling behavior from SO_RCVTIMEO below.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    if answer_automation_webhook(&stream, &dispatcher)? {
        return Ok(());
    }
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_HANDSHAKE_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_HANDSHAKE_MESSAGE_BYTES));
    let allowed_origins = options.allowed_origins.clone();
    let mut socket = accept_hdr_with_config(
        stream,
        move |request: &HandshakeRequest, response: HandshakeResponse| {
            validate_handshake(request, response, &allowed_origins)
        },
        Some(config),
    )
    .context("WebSocket handshake failed")?;
    let hello = read_client_message(&mut socket)?;
    // A pair request is the only legal pre-hello message: park this
    // connection until a connected client answers it, reply, and close —
    // the pairing socket never becomes a session client.
    if let ClientMessage::PairRequest {
        protocol_version,
        device_name,
    } = &hello
    {
        if *protocol_version != PROTOCOL_VERSION {
            write_json(
                &mut socket,
                &ServerMessage::PairDeclined {
                    message: format!(
                        "protocol {protocol_version} is unsupported; expected {PROTOCOL_VERSION}"
                    ),
                },
            )?;
            return Ok(());
        }
        write_json(&mut socket, &ServerMessage::PairPending)?;
        let reply = match dispatcher.request_pair(device_name) {
            waku_base::pairing::PairReply::Granted { token } => ServerMessage::PairGranted {
                token,
                daemon_name: dispatcher.backend.daemon_name(),
            },
            waku_base::pairing::PairReply::Declined { message }
            | waku_base::pairing::PairReply::Busy { message } => {
                ServerMessage::PairDeclined { message }
            }
        };
        write_json(&mut socket, &reply)?;
        return Ok(());
    }
    // `primary` marks the daemon's own bearer token — paired devices and
    // scoped agent credentials are full clients, but they may not mint new
    // listeners (and therefore new credentials) through `setDaemonExposure`.
    let (resume_from, agent, primary) = match hello {
        ClientMessage::Hello {
            protocol_version, ..
        } if protocol_version != PROTOCOL_VERSION => {
            write_json(
                &mut socket,
                &ServerMessage::Rejected {
                    message: format!(
                        "client protocol {protocol_version} does not match daemon protocol {PROTOCOL_VERSION}; press b + enter in the dev watcher, or quit the foreign daemon and relaunch Goddard"
                    ),
                },
            )?;
            return Ok(());
        }
        ClientMessage::Hello {
            token, resume_from, ..
        } if token_matches(expected_token, &token) => (resume_from, None, true),
        ClientMessage::Hello {
            token, resume_from, ..
        } if dispatcher.authenticate_paired(&token) => (resume_from, None, false),
        ClientMessage::Hello { token, .. } => match dispatcher.authenticate_agent(&token) {
            // A scoped agent credential names the Waku task it belongs to.
            // The connection gets command responses but no event replay or
            // broadcast — its token proves nothing about which sessions it
            // may observe.
            Some(agent_task) => (Vec::new(), Some(agent_task), false),
            None => {
                write_json(
                    &mut socket,
                    &ServerMessage::Rejected {
                        message: "authentication failed".into(),
                    },
                )?;
                return Ok(());
            }
        },
        _ => bail!("first daemon message was not a hello"),
    };
    write_json(
        &mut socket,
        &ServerMessage::Hello {
            protocol_version: PROTOCOL_VERSION,
            daemon_version: env!("CARGO_PKG_VERSION").into(),
            daemon_commit: options.build_commit.clone(),
            agent_cli_available: waku_exec::agent_cli_path(options.build_commit.as_deref()).is_ok(),
            task_views_available: true,
            transcript_windows_available: true,
            landing_queue_available: true,
            landing_receipts_available: true,
        },
    )?;
    socket.set_config(|config| {
        config.max_message_size = Some(MAX_WIRE_MESSAGE_BYTES);
        config.max_frame_size = Some(MAX_WIRE_MESSAGE_BYTES);
    });
    socket
        .get_mut()
        .set_read_timeout(Some(SOCKET_POLL_INTERVAL))?;
    // A client that stops reading must not let its outgoing queue grow at the
    // daemon's event rate; a write stalled past this timeout drops it.
    socket
        .get_mut()
        .set_write_timeout(Some(SOCKET_WRITE_STALL_TIMEOUT))?;

    let (outgoing, outgoing_rx) = bounded(MAX_QUEUED_MESSAGES_PER_SUBSCRIBER);
    // Navigation replies never queue behind event fan-out or bulk RPC results.
    // Both lanes stay bounded; the hub's slow-subscriber/replay policy is intact.
    let (navigation_outgoing, navigation_rx) = bounded(NAVIGATION_REQUEST_QUEUE);
    let (subscriber, kicked) = Subscriber::new(outgoing.clone());
    let outgoing = RequestReplies {
        messages: outgoing,
        kicked: subscriber.kicked.clone(),
    };
    let navigation_outgoing = RequestReplies {
        messages: navigation_outgoing,
        kicked: subscriber.kicked.clone(),
    };
    // Agent connections receive no event stream, so they never join the hub.
    // The sentinel id can only ever be their own: real ids count up from 0.
    let subscriber_id = if agent.is_some() {
        u64::MAX
    } else {
        hub.subscribe(&resume_from, subscriber)
    };
    let _subscription = ConnectionSubscription {
        hub: &hub,
        subscriber_id,
    };

    let idle_owner = IdleShutdownConnection {
        backend: dispatcher.backend.clone(),
        owner: Uuid::new_v4(),
    };
    let mut connection_dispatch = ConnectionDispatchState::default();
    let loop_result = (|| -> anyhow::Result<()> {
        let mut read_timeout = SOCKET_POLL_INTERVAL;
        let mut navigation_burst = 0;
        let mut quick_reply = None;
        'connection: while !shutdown.load(Ordering::Acquire) {
            if kicked.try_recv().is_ok() {
                break;
            }
            if !connection_dispatch.retry_pending(&dispatcher, &hub, true) {
                break;
            }
            let started = Instant::now();
            for _ in 0..SOCKET_WRITE_BATCH {
                if kicked.try_recv().is_ok() {
                    break 'connection;
                }
                // Let bulk traffic make progress even during repeated navigation.
                let message = if navigation_burst < NAVIGATION_REPLY_BURST {
                    navigation_rx.try_recv().ok().map(|message| {
                        navigation_burst += 1;
                        message
                    })
                } else {
                    None
                };
                let message = message
                    .or_else(|| {
                        connection_dispatch.responses.pop_front().map(|message| {
                            navigation_burst = 0;
                            message
                        })
                    })
                    .or_else(|| {
                        outgoing_rx.try_recv().ok().map(|message| {
                            navigation_burst = 0;
                            message
                        })
                    })
                    .or_else(|| navigation_rx.try_recv().ok());
                let Some(message) = message else { break };
                if write_server_message(&mut socket, &message).is_err() {
                    break 'connection;
                }
                if let ServerMessage::Response { request_id, .. } = &message
                    && quick_reply.is_some_and(|(id, _)| id == *request_id)
                {
                    quick_reply = None;
                }
                if started.elapsed() >= SOCKET_WRITE_BUDGET {
                    break;
                }
            }
            // A cheap worker can finish just after the socket begins reading.
            // Poll briefly for that reply before returning to the idle interval.
            let waiting_for_quick_reply =
                quick_reply.is_some_and(|(_, deadline)| Instant::now() < deadline);
            let timeout = if outgoing_rx.is_empty()
                && navigation_rx.is_empty()
                && connection_dispatch.responses.is_empty()
                && !waiting_for_quick_reply
            {
                SOCKET_POLL_INTERVAL
            } else {
                BUSY_SOCKET_POLL_INTERVAL
            };
            if timeout != read_timeout {
                socket.get_mut().set_read_timeout(Some(timeout))?;
                read_timeout = timeout;
            }
            match socket.read() {
                Ok(Message::Text(text)) => match serde_json::from_str(text.as_ref()) {
                    Ok(ClientMessage::Request(request)) => {
                        if agent.is_some() && !is_agent_command(&request.command) {
                            let request_id = request.request_id;
                            if !request_id.is_nil() {
                                outgoing.send(ServerMessage::Response {
                                    request_id,
                                    outcome: ResponseOutcome::Error {
                                        error: RpcError::from(anyhow::anyhow!(
                                            "an agent credential may only run agent commands"
                                        )),
                                    },
                                });
                            }
                        } else if matches!(&request.command, Command::GuidedQa { .. }) && !primary {
                            outgoing.send(ServerMessage::Response {
                                request_id: request.request_id,
                                outcome: ResponseOutcome::Error {
                                    error: RpcError::from(anyhow::anyhow!(
                                        "Guided QA requires the daemon owner's client"
                                    )),
                                },
                            });
                        } else if let Command::SetDaemonExposure { exposure } = &request.command {
                            // Listener control lives here rather than in the
                            // dispatch path because only this connection knows
                            // whether the caller presented the primary token.
                            let outcome = if primary {
                                match dispatcher.set_daemon_exposure(exposure.clone()) {
                                    Ok(payload) => ResponseOutcome::Ok { payload },
                                    Err(error) => ResponseOutcome::Error {
                                        error: RpcError::from(error),
                                    },
                                }
                            } else {
                                ResponseOutcome::Error {
                                    error: RpcError::from(anyhow::anyhow!(
                                        "daemon exposure requires the primary authentication token"
                                    )),
                                }
                            };
                            if !request.request_id.is_nil() {
                                outgoing.send(ServerMessage::Response {
                                    request_id: request.request_id,
                                    outcome,
                                });
                            }
                        } else {
                            let priority_reply = is_navigation_request(&request.command)
                                || is_landing_control(&request.command);
                            let replies = if priority_reply {
                                navigation_outgoing.clone()
                            } else {
                                outgoing.clone()
                            };
                            let request_id = request.request_id;
                            let expect_quick_reply = !request_id.is_nil()
                                && (priority_reply || is_health_check(&request.command));
                            if !dispatcher.dispatch_from_connection(
                                request,
                                replies,
                                subscriber_id,
                                agent,
                                &mut connection_dispatch,
                                text.len(),
                            ) {
                                let _ = socket.close(Some(CloseFrame {
                                    code: CloseCode::Again,
                                    reason: "daemon request queue is full; retry shortly".into(),
                                }));
                                break 'connection;
                            }
                            if expect_quick_reply {
                                quick_reply =
                                    Some((request_id, Instant::now() + QUICK_REPLY_POLL_WINDOW));
                            }
                        }
                    }
                    Ok(ClientMessage::PrepareIdleShutdown { request_id }) => {
                        let fence = if primary && options.allow_shutdown {
                            dispatcher
                                .backend
                                .prepare_idle_shutdown(idle_owner.owner, request_id)
                        } else {
                            None
                        };
                        write_json(
                            &mut socket,
                            &ServerMessage::IdleShutdown {
                                request_id,
                                fence,
                                committed: false,
                            },
                        )?;
                    }
                    Ok(ClientMessage::CommitIdleShutdown { request_id, fence }) => {
                        let committed = primary
                            && options.allow_shutdown
                            && dispatcher.backend.commit_idle_shutdown(
                                idle_owner.owner,
                                fence,
                                &|| {
                                    server_shutdown.store(true, Ordering::Release);
                                    shutdown.store(true, Ordering::Release);
                                },
                            );
                        write_json(
                            &mut socket,
                            &ServerMessage::IdleShutdown {
                                request_id,
                                fence: Some(fence),
                                committed,
                            },
                        )?;
                        if committed {
                            break;
                        }
                    }
                    Ok(ClientMessage::ReleaseIdleShutdown { fence }) => {
                        if primary {
                            dispatcher
                                .backend
                                .release_idle_shutdown(idle_owner.owner, fence);
                        }
                    }
                    Ok(ClientMessage::Shutdown) => {
                        if agent.is_none() && options.allow_shutdown {
                            write_json(&mut socket, &ServerMessage::ShuttingDown)?;
                            server_shutdown.store(true, Ordering::Release);
                            shutdown.store(true, Ordering::Release);
                            break;
                        }
                        write_json(
                            &mut socket,
                            &ServerMessage::Rejected {
                                message: "daemon shutdown is managed by its service owner".into(),
                            },
                        )?;
                    }
                    // Late hellos and pair requests are protocol noise on an
                    // authenticated connection — pairing only lives pre-hello.
                    Ok(ClientMessage::Hello { .. } | ClientMessage::PairRequest { .. }) => {}
                    Err(error) => {
                        // A request that fails to decode — a client speaking a
                        // protocol variant this daemon predates, for example —
                        // still carries a request id worth answering; otherwise
                        // the caller waits out its whole response timeout.
                        if let Some(request_id) = undecodable_request_id(&text) {
                            outgoing.send(ServerMessage::Response {
                                request_id,
                                outcome: ResponseOutcome::Error {
                                    error: RpcError::from(anyhow::anyhow!(
                                        "daemon could not decode request: {error}"
                                    )),
                                },
                            });
                        }
                        eprintln!("goddard-daemon ignored invalid message: {error}");
                    }
                },
                Ok(Message::Close(_)) => {
                    let _ = socket.flush();
                    break;
                }
                Ok(Message::Ping(_)) => {
                    let _ = socket.flush();
                }
                Ok(_) => {}
                Err(tungstenite::Error::Io(error)) if retryable_io(&error) => {}
                Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                    break;
                }
                Err(error) => return Err(error).context("Goddard daemon WebSocket failed"),
            }
        }
        Ok(())
    })();
    // A disconnected client cannot consume output. Drop its receivers before
    // draining deferred admissions so completed handlers cannot block on a
    // full response channel.
    drop(outgoing_rx);
    drop(navigation_rx);
    connection_dispatch.finish_after_disconnect(&dispatcher, &hub);
    loop_result
}

/// The daemon's one plain-HTTP route: `POST /automations/{id}/trigger?key=…`
/// fires a webhook-armed automation. Webhook callers do not speak the
/// WebSocket protocol, so the request line is sniffed before the handshake;
/// anything else falls through with the peeked bytes untouched. `Ok(true)`
/// means a response was written and the connection is done.
fn answer_automation_webhook(
    stream: &TcpStream,
    dispatcher: &RequestDispatcher,
) -> anyhow::Result<bool> {
    let mut buffer = [0u8; MAX_REQUEST_LINE_BYTES];
    let started = Instant::now();
    let line = loop {
        // Peeking leaves the bytes in the socket: each attempt must replace
        // the previous prefix rather than append another copy of it.
        match stream.peek(&mut buffer) {
            Ok(0) => return Ok(false),
            Ok(read) => {
                if let Some(end) = buffer[..read].windows(2).position(|pair| pair == b"\r\n") {
                    break String::from_utf8_lossy(&buffer[..end]).into_owned();
                }
                if read == buffer.len() {
                    return Ok(false);
                }
                // A partial prefix makes peek return immediately even with a
                // socket read timeout, so bound and yield this wait too.
                if started.elapsed() >= Duration::from_secs(5) {
                    bail!("timed out waiting for the daemon request line");
                }
                std::thread::sleep(SOCKET_POLL_INTERVAL);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error).context("could not peek at the daemon request"),
        }
    };
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();
    if !target.starts_with("/automations/") {
        return Ok(false);
    }
    let respond = |status: StatusCode, body: String| -> anyhow::Result<bool> {
        let mut writer = io::BufWriter::new(stream);
        write!(
            writer,
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )?;
        writer.flush()?;
        // FIN follows the response, then drain whatever the caller still
        // had in flight — closing with unread request data would RST the
        // connection and could cost the caller the response.
        stream.shutdown(std::net::Shutdown::Write).ok();
        let mut inbound = stream;
        let _ = io::copy(&mut inbound, &mut io::sink());
        Ok(true)
    };
    if method != "POST" {
        return respond(
            StatusCode::METHOD_NOT_ALLOWED,
            "{\"error\":\"automation triggers require POST\"}".to_owned(),
        );
    }
    let path = target.split('?').next().unwrap_or_default();
    let id = path
        .strip_prefix("/automations/")
        .and_then(|route| route.strip_suffix("/trigger"))
        .and_then(|id| Uuid::parse_str(id).ok());
    let Some(id) = id else {
        return respond(
            StatusCode::NOT_FOUND,
            "{\"error\":\"unknown webhook endpoint\"}".to_owned(),
        );
    };
    let key = target
        .split_once('?')
        .map(|(_, query)| query)
        .and_then(|query| query.split('&').find_map(|pair| pair.strip_prefix("key=")))
        .unwrap_or_default();
    match dispatcher.trigger_automation_webhook(id, key) {
        Ok(Some(run)) => respond(
            StatusCode::OK,
            serde_json::json!({ "runId": run.id, "status": run.status }).to_string(),
        ),
        Ok(None) => respond(
            StatusCode::NOT_FOUND,
            "{\"error\":\"unknown automation\"}".to_owned(),
        ),
        Err(error) => respond(
            StatusCode::CONFLICT,
            serde_json::json!({ "error": format!("{error:#}") }).to_string(),
        ),
    }
}

fn validate_handshake(
    request: &HandshakeRequest,
    response: HandshakeResponse,
    allowed_origins: &HashSet<String>,
) -> Result<HandshakeResponse, ErrorResponse> {
    if request.uri().path() != "/v1" {
        return Err(handshake_error(
            StatusCode::NOT_FOUND,
            "unknown daemon endpoint",
        ));
    }
    let is_native_client = request
        .headers()
        .get(NATIVE_CLIENT_HEADER)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == NATIVE_CLIENT_HEADER_VALUE);
    if let Some(origin) = request.headers().get(ORIGIN) {
        let allowed = origin
            .to_str()
            .ok()
            .is_some_and(|origin| allowed_origins.contains(origin));
        if !allowed && !is_native_client {
            return Err(handshake_error(
                StatusCode::FORBIDDEN,
                "WebSocket origin is not allowed",
            ));
        }
    }
    Ok(response)
}

fn handshake_error(status: StatusCode, message: &str) -> ErrorResponse {
    tungstenite::http::Response::builder()
        .status(status)
        .body(Some(message.to_owned()))
        .expect("static WebSocket rejection is valid")
}

fn token_matches(expected: &str, candidate: &str) -> bool {
    expected.as_bytes().ct_eq(candidate.as_bytes()).into()
}

/// The whole command surface a scoped agent credential can reach. These are
/// deliberately absent from `command_targets_runtime` so they dispatch on
/// their own workers — the backend serializes target-session delivery itself.
/// Cross-task commands sit behind `agent_tools_enabled`; self-rename has a
/// per-task grant. Project-map queries obey their own experiment toggle,
/// and custom commands use the agent settings surface.
fn is_agent_command(command: &Command) -> bool {
    matches!(
        command,
        Command::Boss { .. }
            | Command::AgentCreateSession { .. }
            | Command::AgentPrompt { .. }
            | Command::AgentOpenTerminal
            | Command::AgentWireframe { .. }
            | Command::WireframeComments { .. }
            | Command::AgentRenameSelf { .. }
            | Command::AgentScratch { .. }
            | Command::AgentProposeArchive { .. }
            | Command::AgentLand { .. }
            | Command::AgentMergeSubmit
            | Command::AgentReadSession { .. }
            | Command::AgentSearchSessions { .. }
            | Command::AgentHistorySearch { .. }
            | Command::AgentProjectMap { .. }
            | Command::AgentWorkspaceInspect { .. }
            | Command::AgentAsk { .. }
            | Command::AgentResources { .. }
            | Command::AgentListModels
            | Command::AgentComputerUse { .. }
            | Command::AgentComputerUseRun { .. }
            | Command::AgentComputerUseReset
            | Command::UpsertCustomCommand { .. }
            | Command::RemoveCustomCommand { .. }
            | Command::ListCustomCommands
    )
}

fn command_targets_runtime(command: &Command) -> bool {
    matches!(
        command,
        Command::AttachSession
            | Command::CheckSubmission { .. }
            | Command::LookupSubmission { .. }
            | Command::Start { .. }
            | Command::PromptWithConfiguration { .. }
            | Command::Prompt { .. }
            | Command::Steer { .. }
            | Command::Cancel
            | Command::CancelComputerUse
            | Command::ReloadMcpServers
            | Command::RefreshBackgroundWork
            | Command::StopBackgroundWork { .. }
            | Command::Respond { .. }
            | Command::RespondUserInput { .. }
            | Command::ClarifyUserInput { .. }
            | Command::CancelUserInput { .. }
            | Command::RunComputerTool { .. }
            | Command::RejectComputerTool { .. }
            | Command::ApplyOptions { .. }
            | Command::Rollback { .. }
            | Command::Fork { .. }
            | Command::ForkSessionFromResponse { .. }
            | Command::SwitchSessionProvider { .. }
            | Command::RewindSessionToMessage { .. }
            | Command::OpenTerminal { .. }
            | Command::OpenCommandTerminal { .. }
            | Command::WriteTerminal { .. }
            | Command::ResizeTerminal { .. }
            | Command::CloseTerminal
            | Command::CloseSession
            | Command::RemoveSession
    )
}

fn is_subprocess_heavy(command: &Command) -> bool {
    if is_landing_control(command) {
        return false;
    }
    matches!(
        command,
        Command::Transcribe { .. }
            | Command::DownloadWhistleModel
            | Command::ProbeProvider { .. }
            | Command::LoadUsageHistory { .. }
            | Command::ListProviderSessions { .. }
            | Command::LoadProviderSession { .. }
            | Command::ForkProviderSession { .. }
            | Command::GuidedQa { .. }
            | Command::Workspace { .. }
            | Command::GetProjectSyncInfo { .. }
            | Command::PushProjectSync { .. }
            | Command::PullProjectSync { .. }
            | Command::SyncProjectWithFriend { .. }
            | Command::EmployeeComposerPrompt { .. }
            | Command::Boss {
                operation: waku_protocol::boss::BossOperation::Duo { .. }
                    | waku_protocol::boss::BossOperation::SubmitChatPrompt { .. }
                    | waku_protocol::boss::BossOperation::QaReport {
                        action: waku_protocol::qa_reports::QaReportAction::Send { .. }
                            | waku_protocol::qa_reports::QaReportAction::LinkRepair { .. },
                        ..
                    }
                    | waku_protocol::boss::BossOperation::Summon { .. }
                    | waku_protocol::boss::BossOperation::TaskHandoffs
                    | waku_protocol::boss::BossOperation::Counsel { .. }
                    | waku_protocol::boss::BossOperation::CreatePlan { .. }
                    | waku_protocol::boss::BossOperation::Automation { .. }
                    | waku_protocol::boss::BossOperation::Control { .. }
                    | waku_protocol::boss::BossOperation::ReportBlocker { .. }
                    | waku_protocol::boss::BossOperation::Eval { .. }
            }
            | Command::AgentCreateSession { .. }
            | Command::AgentPrompt { .. }
            | Command::AgentAsk { .. }
            | Command::AgentLand { .. }
            | Command::AgentMergeSubmit
            | Command::InspectMergeSubmitBackup { .. }
            | Command::ConfigureMergeSubmitBackup { .. }
            | Command::RetryMergeSubmitBackup { .. }
            | Command::ListSubmittedCommits
            | Command::AgentProjectMap { .. }
            | Command::AgentWorkspaceInspect { .. }
            | Command::AgentWireframe { .. }
            | Command::WireframeComments { .. }
            | Command::StartIntegrationAuth { .. }
            | Command::ConnectIntegration { .. }
    )
}

fn is_long_control_wait(command: &Command) -> bool {
    matches!(
        command,
        Command::SandboxSignIn { .. }
            | Command::ProbeFriend { .. }
            | Command::SendFriendRequest { .. }
            | Command::SendFileToFriend { .. }
            | Command::FriendStatus { .. }
            | Command::SendMessageToFriend { .. }
            | Command::GetFriendSessions { .. }
            | Command::WatchFriendSession { .. }
    )
}

/// Task mounting and file previews use this responsive lane.
/// Attach stays in the runtime mailbox and its original outbound FIFO: its
/// replay events must still arrive before the attach response.
fn is_navigation_request(command: &Command) -> bool {
    matches!(
        command,
        Command::HydrateSession { .. }
            | Command::Boss {
                operation: waku_protocol::boss::BossOperation::Open { .. }
            }
            | Command::Workspace {
                operation: WorkspaceOperation::ReadTextFile { .. }
                    | WorkspaceOperation::ReadBinaryFile { .. }
            }
    )
}

fn is_landing_control(command: &Command) -> bool {
    matches!(
        command,
        Command::Workspace {
            operation: WorkspaceOperation::LandingJob { .. }
                | WorkspaceOperation::LandingSnapshot { .. }
                | WorkspaceOperation::CancelQueuedLanding { .. }
        }
    )
}

fn is_health_check(command: &Command) -> bool {
    matches!(
        command,
        Command::GetSettings | Command::GetDaemonStats
    )
}

fn run_runtime_mailbox(
    session_id: Uuid,
    mailbox_id: Uuid,
    requests: Receiver<DispatchedRequest>,
    mailbox_registry: Weak<Mutex<HashMap<Uuid, RuntimeMailbox>>>,
    backend: Arc<dyn Backend>,
    hub: Arc<Hub>,
    active: Arc<Mutex<Option<Arc<RuntimeCancellation>>>>,
) {
    let mut active_runtime_id = None;
    let mut pending = None;
    loop {
        let mut dispatched = match pending.take() {
            Some(request) => request,
            None => match requests.recv() {
                Ok(request) => request,
                Err(_) => return,
            },
        };
        drop(dispatched.queued_bytes.take());
        let runtime_id = dispatched.request.runtime_id;
        let starts_runtime = matches!(
            &dispatched.request.command,
            Command::Start { .. }
                | Command::OpenTerminal { .. }
                | Command::OpenCommandTerminal { .. }
        );
        let closes_runtime = matches!(
            &dispatched.request.command,
            Command::CloseSession
                | Command::CloseTerminal
                | Command::RemoveSession
                | Command::SwitchSessionProvider { .. }
        );
        let removes_session = matches!(&dispatched.request.command, Command::RemoveSession);
        let switches_provider = matches!(
            &dispatched.request.command,
            Command::SwitchSessionProvider { .. }
        );
        let cancellation = Arc::new(RuntimeCancellation {
            signalled_operation: dispatched.signalled_operation,
            ..RuntimeCancellation::default()
        });
        *active.lock() = Some(cancellation.clone());
        let handled = handle_request_with_cancellation(
            dispatched.request,
            dispatched.outgoing,
            dispatched.source_subscriber_id,
            dispatched.agent,
            backend.clone(),
            hub.clone(),
            Some(&cancellation),
        );
        active.lock().take();

        if handled.executed {
            if starts_runtime {
                active_runtime_id =
                    matches!(&handled.outcome, ResponseOutcome::Ok { .. }).then_some(runtime_id);
            } else if let ResponseOutcome::Ok {
                payload:
                    ResponsePayload::SubmissionState {
                        runtime_id: Some(attached_runtime_id),
                        ..
                    }
                    | ResponsePayload::SessionRuntime {
                        runtime_id: Some(attached_runtime_id),
                        ..
                    },
            } = &handled.outcome
            {
                // A replacement mailbox can rediscover a provider runtime
                // that survived its previous actor worker.
                active_runtime_id = Some(*attached_runtime_id);
            } else if closes_runtime {
                if matches!(&handled.outcome, ResponseOutcome::Ok { .. }) {
                    if switches_provider {
                        // The backend already retired the old runtime under its lifecycle lock.
                        active_runtime_id = None;
                    } else if removes_session || active_runtime_id == Some(runtime_id) {
                        hub.end_runtime(session_id, (!removes_session).then_some(runtime_id));
                        active_runtime_id = None;
                    }
                }
            } else if active_runtime_id.is_none()
                && !matches!(
                    &handled.outcome,
                    ResponseOutcome::Ok {
                        payload: ResponsePayload::SessionRuntime { .. }
                            | ResponsePayload::SubmissionState { .. }
                    }
                )
                && matches!(&handled.outcome, ResponseOutcome::Ok { .. })
            {
                // Recover the supervisor state if a previous mailbox worker
                // exited unexpectedly while the backend runtime stayed alive.
                active_runtime_id = Some(runtime_id);
            }
        }

        if active_runtime_id.is_none() {
            pending =
                take_queued_request_or_retire(session_id, mailbox_id, &requests, &mailbox_registry);
            if pending.is_none() {
                return;
            }
        }
    }
}

fn take_queued_request_or_retire(
    session_id: Uuid,
    mailbox_id: Uuid,
    requests: &Receiver<DispatchedRequest>,
    mailbox_registry: &Weak<Mutex<HashMap<Uuid, RuntimeMailbox>>>,
) -> Option<DispatchedRequest> {
    let Some(mailbox_registry) = mailbox_registry.upgrade() else {
        return requests.try_recv().ok();
    };
    // Dispatchers send while holding this same lock. Therefore an empty
    // receiver followed by removal is atomic with respect to a new command:
    // it either joins this actor before retirement or creates its successor.
    let mut mailboxes = mailbox_registry.lock();
    match requests.try_recv() {
        Ok(request) => Some(request),
        Err(crossbeam_channel::TryRecvError::Empty) => {
            if mailboxes
                .get(&session_id)
                .is_some_and(|mailbox| mailbox.id == mailbox_id)
            {
                mailboxes.remove(&session_id);
            }
            None
        }
        Err(crossbeam_channel::TryRecvError::Disconnected) => None,
    }
}

struct HandledRequest {
    outcome: ResponseOutcome,
    executed: bool,
}

enum TaskCatalogAction {
    None,
    Load,
    Save { projects: Vec<Project> },
    RemoveProject { project_id: Uuid },
    Changed,
}

fn handle_request(
    request: Request,
    outgoing: RequestReplies,
    source_subscriber_id: u64,
    agent: Option<Uuid>,
    backend: Arc<dyn Backend>,
    hub: Arc<Hub>,
) -> HandledRequest {
    handle_request_with_cancellation(
        request,
        outgoing,
        source_subscriber_id,
        agent,
        backend,
        hub,
        None,
    )
}

fn handle_request_with_cancellation(
    request: Request,
    outgoing: RequestReplies,
    source_subscriber_id: u64,
    agent: Option<Uuid>,
    backend: Arc<dyn Backend>,
    hub: Arc<Hub>,
    cancellation: Option<&RuntimeCancellation>,
) -> HandledRequest {
    handle_request_inner(
        request,
        outgoing,
        source_subscriber_id,
        agent,
        backend,
        hub,
        cancellation.map_or(RequestExecution::Normal, RequestExecution::Runtime),
    )
}

enum RequestExecution<'a> {
    Normal,
    Runtime(&'a RuntimeCancellation),
    Checkpoint(CheckpointAction),
}

fn handle_request_inner(
    request: Request,
    outgoing: RequestReplies,
    source_subscriber_id: u64,
    agent: Option<Uuid>,
    backend: Arc<dyn Backend>,
    hub: Arc<Hub>,
    execution: RequestExecution<'_>,
) -> HandledRequest {
    let request_id = request.request_id;
    let notification = request_id.is_nil();
    let session_id = request.session_id;
    let runtime_id = request.runtime_id;
    let task_catalog_action = task_catalog_action(&request.command);
    let resolved_attention = match &request.command {
        Command::Respond { request_id, .. }
        | Command::RespondUserInput { request_id, .. }
        | Command::ClarifyUserInput { request_id, .. }
        | Command::CancelUserInput { request_id } => Some(request_id.clone()),
        _ => None,
    };
    // A fire-and-forget command gets no response, so a rejection must be
    // named before the request moves into the backend for the log line
    // below to know what failed.
    let command_kind = notification.then(|| command_kind(&request.command));
    let starts_runtime = matches!(
        &request.command,
        Command::Start { .. } | Command::OpenTerminal { .. } | Command::OpenCommandTerminal { .. }
    );
    let (outcome, executed) = if agent.is_some() && !is_agent_command(&request.command) {
        // A scoped credential is confined to the agent command surface no
        // matter which dispatch path a request arrived on.
        (
            ResponseOutcome::Error {
                error: RpcError::from(anyhow::anyhow!(
                    "an agent credential may only run agent commands"
                )),
            },
            false,
        )
    } else if !notification && let Some(cached) = hub.cached_response(request_id) {
        (cached, false)
    } else {
        if starts_runtime {
            hub.begin_runtime(session_id, runtime_id);
        }
        let events = hub
            .event_sink(session_id, runtime_id)
            .with_source_subscriber(source_subscriber_id);
        use waku_base::subprocess::{InteractiveOperation, with_interactive_permits};
        let interactive = match &request.command {
            Command::Workspace {
                operation: WorkspaceOperation::InspectCheckoutStatus { .. },
            } => Some(InteractiveOperation::CheckoutStatus),
            Command::Workspace {
                operation: WorkspaceOperation::CaptureTurnStart { .. },
            } => Some(InteractiveOperation::PromptStart),
            _ => None,
        };
        let handle = || match execution {
            RequestExecution::Checkpoint(capture) => capture(),
            RequestExecution::Runtime(cancellation) => {
                backend.handle_with_cancellation(request, events, agent, cancellation)
            }
            RequestExecution::Normal => backend.handle(request, events, agent),
        };
        let result = match interactive {
            Some(class) => with_interactive_permits(class, handle),
            None => handle(),
        };
        let outcome = match result {
            Ok(payload) => ResponseOutcome::Ok { payload },
            Err(error) => ResponseOutcome::Error {
                error: RpcError::from(error),
            },
        };
        if !notification {
            hub.cache_response(request_id, outcome.clone());
        }
        (outcome, true)
    };
    if executed
        && matches!(&outcome, ResponseOutcome::Ok { .. })
        && let Some(request_id) = resolved_attention
        && let Some(attention) = hub.state.lock().task_attention.get_mut(&session_id)
    {
        attention.resolve(&request_id);
    }
    if executed && starts_runtime && matches!(&outcome, ResponseOutcome::Error { .. }) {
        hub.end_runtime(session_id, Some(runtime_id));
    }
    if executed {
        match (&task_catalog_action, &outcome) {
            (
                TaskCatalogAction::Load,
                ResponseOutcome::Ok {
                    payload:
                        ResponsePayload::TaskState {
                            projects, sessions, ..
                        },
                },
            ) => hub.replace_task_catalog(projects, sessions),
            (
                TaskCatalogAction::Save { projects },
                ResponseOutcome::Ok {
                    payload: ResponsePayload::TaskStateSaved { sessions },
                },
            ) => hub.task_state_saved(source_subscriber_id, projects, sessions),
            (TaskCatalogAction::RemoveProject { project_id }, ResponseOutcome::Ok { .. }) => {
                hub.task_project_removed(source_subscriber_id, *project_id)
            }
            (TaskCatalogAction::Changed, ResponseOutcome::Ok { .. }) => {
                hub.task_state_changed(source_subscriber_id);
            }
            _ => {}
        }
    }
    if !notification {
        outgoing.send(ServerMessage::Response {
            request_id,
            outcome: outcome.clone(),
        });
    } else if let ResponseOutcome::Error { error } = &outcome {
        // No response channel exists — without this line a rejected
        // prompt, e.g. one sent to a runtime the daemon already retired,
        // leaves no trace anywhere.
        eprintln!(
            "goddard-daemon: fire-and-forget {} for session {session_id} failed: {}",
            command_kind.unwrap_or("command"),
            error.message
        );
    }
    HandledRequest { outcome, executed }
}

/// A command's wire `type` tag — the `#[serde(tag)]` name the client
/// sent — for naming pool jobs and fire-and-forget failures without
/// serializing payloads (prompt text, attachments) just to read the tag.
fn command_kind(command: &Command) -> &'static str {
    match command {
        Command::Boss { .. } => "boss",
        Command::GuidedQa { .. } => "guidedQa",
        Command::EmployeeComposerPrompt { .. } => "employeeComposerPrompt",
        Command::SetTaskView { .. } => "setTaskView",
        Command::AttachSession => "attachSession",
        Command::CheckSubmission { .. } => "checkSubmission",
        Command::LookupSubmission { .. } => "lookupSubmission",
        Command::Start { .. } => "start",
        Command::PromptWithConfiguration { .. } => "promptWithConfiguration",
        Command::Prompt { .. } => "prompt",
        Command::Steer { .. } => "steer",
        Command::Compact => "compact",
        Command::Cancel => "cancel",
        Command::CancelComputerUse => "cancelComputerUse",
        Command::ReloadMcpServers => "reloadMcpServers",
        Command::RefreshBackgroundWork => "refreshBackgroundWork",
        Command::StopBackgroundWork { .. } => "stopBackgroundWork",
        Command::Respond { .. } => "respond",
        Command::RespondUserInput { .. } => "respondUserInput",
        Command::ClarifyUserInput { .. } => "clarifyUserInput",
        Command::CancelUserInput { .. } => "cancelUserInput",
        Command::Goal { .. } => "goal",
        Command::ClaimManagedGoalTurn { .. } => "claimManagedGoalTurn",
        Command::RunComputerTool { .. } => "runComputerTool",
        Command::RejectComputerTool { .. } => "rejectComputerTool",
        Command::ApplyOptions { .. } => "applyOptions",
        Command::Rollback { .. } => "rollback",
        Command::Fork { .. } => "fork",
        Command::GetSettings => "getSettings",
        Command::UpdateSettings { .. } => "updateSettings",
        Command::GetDaemonStats => "getDaemonStats",
        Command::SetDaemonExposure { .. } => "setDaemonExposure",
        Command::UpsertCustomCommand { .. } => "upsertCustomCommand",
        Command::RemoveCustomCommand { .. } => "removeCustomCommand",
        Command::ListCustomCommands => "listCustomCommands",
        Command::ProbeProvider { .. } => "probeProvider",
        Command::SandboxSignIn { .. } => "sandboxSignIn",
        Command::SandboxAuthStatus { .. } => "sandboxAuthStatus",
        Command::FetchPlanUsage { .. } => "fetchPlanUsage",
        Command::ConsumeCodexResetCredit { .. } => "consumeCodexResetCredit",
        Command::ProbeComputerPermissions { .. } => "probeComputerPermissions",
        Command::Transcribe { .. } => "transcribe",
        Command::GetWhistleStatus => "getWhistleStatus",
        Command::DownloadWhistleModel => "downloadWhistleModel",
        Command::LoadUsageHistory { .. } => "loadUsageHistory",
        Command::LoadSkills { .. } => "loadSkills",
        Command::SetSkillsEnabled { .. } => "setSkillsEnabled",
        Command::TrashSkills { .. } => "trashSkills",
        Command::LoadTaskState => "loadTaskState",
        Command::SetTaskCompletionRead { .. } => "setTaskCompletionRead",
        Command::SaveTaskState { .. } => "saveTaskState",
        Command::SaveLandingReceipt { .. } => "saveLandingReceipt",
        Command::ApplySidebarIntent { .. } => "applySidebarIntent",
        Command::UpdateTaskMetadata { .. } => "updateTaskMetadata",
        Command::SwitchSessionProvider { .. } => "switchSessionProvider",
        Command::RemoveSession => "removeSession",
        Command::RemoveProject { .. } => "removeProject",
        Command::RefreshSessionHistory { .. } => "refreshSessionHistory",
        Command::HydrateSession { .. } => "hydrateSession",
        Command::ReadTranscriptWindow { .. } => "readTranscriptWindow",
        Command::ReadTranscriptPayload { .. } => "readTranscriptPayload",
        Command::FindTranscript { .. } => "findTranscript",
        Command::IndexSession => "indexSession",
        Command::SearchSessionMessages { .. } => "searchSessionMessages",
        Command::ListProviderSessions { .. } => "listProviderSessions",
        Command::LoadProviderSession { .. } => "loadProviderSession",
        Command::Evaluate { .. } => "evaluate",
        Command::TestEvalConnection { .. } => "testEvalConnection",
        Command::GetInferenceCredential { .. } => "getInferenceCredential",
        Command::LoadEvalUsage => "loadEvalUsage",
        Command::RouteTask { .. } => "routeTask",
        Command::RecordRouteOverride { .. } => "recordRouteOverride",
        Command::RecordRouteClass { .. } => "recordRouteClass",
        Command::ListIntegrations => "listIntegrations",
        Command::ConnectIntegration { .. } => "connectIntegration",
        Command::SetIntegrationProviders { .. } => "setIntegrationProviders",
        Command::DisconnectIntegration { .. } => "disconnectIntegration",
        Command::StartIntegrationAuth { .. } => "startIntegrationAuth",
        Command::LoadComposerDrafts => "loadComposerDrafts",
        Command::SaveComposerDrafts { .. } => "saveComposerDrafts",
        Command::ApplyComposerDraftChanges { .. } => "applyComposerDraftChanges",
        Command::StoreBlob { .. } => "storeBlob",
        Command::ImportAttachment { .. } => "importAttachment",
        Command::ImportPathAttachment { .. } => "importPathAttachment",
        Command::ReadBlob { .. } => "readBlob",
        Command::ReadAttachment { .. } => "readAttachment",
        Command::SweepBlobs => "sweepBlobs",
        Command::ForkSessionFromResponse { .. } => "forkSessionFromResponse",
        Command::RewindSessionToMessage { .. } => "rewindSessionToMessage",
        Command::ForkProviderSession { .. } => "forkProviderSession",
        Command::Workspace { .. } => "workspace",
        Command::OpenTerminal { .. } => "openTerminal",
        Command::OpenCommandTerminal { .. } => "openCommandTerminal",
        Command::WriteTerminal { .. } => "writeTerminal",
        Command::ResizeTerminal { .. } => "resizeTerminal",
        Command::CloseTerminal => "closeTerminal",
        Command::CloseSession => "closeSession",
        Command::AgentCreateSession { .. } => "agentCreateSession",
        Command::AgentPrompt { .. } => "agentPrompt",
        Command::AgentOpenTerminal => "agentOpenTerminal",
        Command::AgentWireframe { .. } => "agentWireframe",
        Command::WireframeComments { .. } => "wireframeComments",
        Command::AgentRenameSelf { .. } => "agentRenameSelf",
        Command::AgentScratch { .. } => "agentScratch",
        Command::AgentProposeArchive { .. } => "agentProposeArchive",
        Command::AgentLand { .. } => "agentLand",
        Command::AgentMergeSubmit => "agentMergeSubmit",
        Command::InspectMergeSubmitBackup { .. } => "inspectMergeSubmitBackup",
        Command::ConfigureMergeSubmitBackup { .. } => "configureMergeSubmitBackup",
        Command::RetryMergeSubmitBackup { .. } => "retryMergeSubmitBackup",
        Command::ListSubmittedCommits => "listSubmittedCommits",
        Command::CancelQueuedPrompt { .. } => "cancelQueuedPrompt",
        Command::SetDesktopQueuedPrompt { .. } => "setDesktopQueuedPrompt",
        Command::GetFriends => "getFriends",
        Command::SendFriendRequest { .. } => "sendFriendRequest",
        Command::RespondFriendRequest { .. } => "respondFriendRequest",
        Command::WithdrawFriendRequest { .. } => "withdrawFriendRequest",
        Command::RemoveFriend { .. } => "removeFriend",
        Command::SendFileToFriend { .. } => "sendFileToFriend",
        Command::FriendStatus { .. } => "friendStatus",
        Command::SendMessageToFriend { .. } => "sendMessageToFriend",
        Command::CancelTransfer { .. } => "cancelTransfer",
        Command::ProbeFriend { .. } => "probeFriend",
        Command::SetFriendDisplayName { .. } => "setFriendDisplayName",
        Command::SetFriendNickname { .. } => "setFriendNickname",
        Command::GetAutomations => "getAutomations",
        Command::UpsertAutomation { .. } => "upsertAutomation",
        Command::RemoveAutomation { .. } => "removeAutomation",
        Command::RunAutomationNow { .. } => "runAutomationNow",
        Command::AgentReadSession { .. } => "agentReadSession",
        Command::AgentSearchSessions { .. } => "agentSearchSessions",
        Command::AgentHistorySearch { .. } => "agentHistorySearch",
        Command::AgentProjectMap { .. } => "agentProjectMap",
        Command::AgentWorkspaceInspect { .. } => "agentWorkspaceInspect",
        Command::AgentAsk { .. } => "agentAsk",
        Command::AgentResources { .. } => "agentResources",
        Command::AgentListModels => "agentListModels",
        Command::AgentComputerUse { .. } => "agentComputerUse",
        Command::AgentComputerUseRun { .. } => "agentComputerUseRun",
        Command::AgentComputerUseReset => "agentComputerUseReset",
        Command::GetProjectSyncInfo { .. } => "getProjectSyncInfo",
        Command::PushProjectSync { .. } => "pushProjectSync",
        Command::PullProjectSync { .. } => "pullProjectSync",
        Command::SyncProjectWithFriend { .. } => "syncProjectWithFriend",
        Command::ShareProjectWithFriend { .. } => "shareProjectWithFriend",
        Command::UnshareProjectWithFriend { .. } => "unshareProjectWithFriend",
        Command::EnableFriendSync { .. } => "enableFriendSync",
        Command::DisableFriendSync { .. } => "disableFriendSync",
        Command::SetFriendSyncConfig { .. } => "setFriendSyncConfig",
        Command::FriendSyncNow { .. } => "friendSyncNow",
        Command::FriendSyncAlertAction { .. } => "friendSyncAlertAction",
        Command::GetFriendSyncBranches { .. } => "getFriendSyncBranches",
        Command::SetFriendSessionSharing { .. } => "setFriendSessionSharing",
        Command::GetFriendSessions { .. } => "getFriendSessions",
        Command::WatchFriendSession { .. } => "watchFriendSession",
        Command::UnwatchFriendSession { .. } => "unwatchFriendSession",
        Command::GetPairing => "getPairing",
        Command::RespondPairRequest { .. } => "respondPairRequest",
        Command::RevokePairedClient { .. } => "revokePairedClient",
    }
}

/// The stats key for a pooled request, with an operation tag for commands
/// that combine work with very different costs.
fn pool_job_label(command: &Command) -> String {
    match command {
        Command::Workspace { operation } => {
            format!("workspace:{}", workspace_operation_kind(operation))
        }
        Command::AgentResources { operation } => {
            use waku_protocol::resources::ResourceOperation;
            let name = match operation {
                ResourceOperation::Acquire { .. } => "acquire",
                ResourceOperation::Admission { .. } => "admission",
                ResourceOperation::Attach { .. } => "attach",
                ResourceOperation::Finish { .. } => "finish",
                ResourceOperation::Reanchor { .. } => "reanchor",
                ResourceOperation::Release { .. } => "release",
                ResourceOperation::Cancel { .. } => "cancel",
                ResourceOperation::Status { .. } => "status",
                ResourceOperation::LeaseStatus { .. } => "leaseStatus",
            };
            format!("agentResources:{name}")
        }
        _ => command_kind(command).to_owned(),
    }
}

/// A workspace operation's wire `type` tag — the `workspace` half of the
/// pool label comes from [`command_kind`].
fn workspace_operation_kind(operation: &WorkspaceOperation) -> &'static str {
    match operation {
        WorkspaceOperation::RecoverTaskWorkspace { .. } => "recoverTaskWorkspace",

        WorkspaceOperation::StartLanding { .. } => "startLanding",
        WorkspaceOperation::LandingJob { .. } => "landingJob",
        WorkspaceOperation::LandingQueue { .. } => "landingQueue",
        WorkspaceOperation::LandingSnapshot { .. } => "landingSnapshot",
        WorkspaceOperation::CancelQueuedLanding { .. } => "cancelQueuedLanding",
        WorkspaceOperation::ListTree { .. } => "listTree",
        WorkspaceOperation::BrowseDirectory { .. } => "browseDirectory",
        WorkspaceOperation::ReadTextFile { .. } => "readTextFile",
        WorkspaceOperation::ReadBinaryFile { .. } => "readBinaryFile",
        WorkspaceOperation::WriteTextFile { .. } => "writeTextFile",
        WorkspaceOperation::ListProjectFiles { .. } => "listProjectFiles",
        WorkspaceOperation::SearchDirectories { .. } => "searchDirectories",
        WorkspaceOperation::DiscoverSlashCommands { .. } => "discoverSlashCommands",
        WorkspaceOperation::CreateProjectlessWorkspace { .. } => "createProjectlessWorkspace",
        WorkspaceOperation::MigrateProjectlessWorkspace { .. } => "migrateProjectlessWorkspace",
        WorkspaceOperation::ArchiveProjectlessWorkspace { .. } => "archiveProjectlessWorkspace",
        WorkspaceOperation::RestoreProjectlessWorkspace { .. } => "restoreProjectlessWorkspace",
        WorkspaceOperation::DeleteProjectlessWorkspace { .. } => "deleteProjectlessWorkspace",
        WorkspaceOperation::InspectBranchMetadata {
            identity_only: true,
            ..
        } => "inspectBranchMetadata:identity",
        WorkspaceOperation::InspectBranchMetadata { .. } => "inspectBranchMetadata",
        WorkspaceOperation::InspectUpstreamStatus { .. } => "inspectUpstreamStatus",
        WorkspaceOperation::InspectBranches { .. } => "inspectBranches",
        WorkspaceOperation::CheckoutBranch { .. } => "checkoutBranch",
        WorkspaceOperation::ResetWorktree { .. } => "resetWorktree",
        WorkspaceOperation::CreateWorktree { .. } => "createWorktree",
        WorkspaceOperation::CreateWorktreeFromCheckout { .. } => "createWorktreeFromCheckout",
        WorkspaceOperation::RemoveWorktree { .. } => "removeWorktree",
        WorkspaceOperation::EnsureWorktree { .. } => "ensureWorktree",
        WorkspaceOperation::GitCommonDir { .. } => "gitCommonDir",
        WorkspaceOperation::ListWorktrees { .. } => "listWorktrees",
        WorkspaceOperation::ListRepoBranches { .. } => "listRepoBranches",
        WorkspaceOperation::FetchRemote { .. } => "fetchRemote",
        WorkspaceOperation::DeleteBranches { .. } => "deleteBranches",
        WorkspaceOperation::PruneWorktrees { .. } => "pruneWorktrees",
        WorkspaceOperation::RepairWorktrees { .. } => "repairWorktrees",
        WorkspaceOperation::InspectCommit { .. } => "inspectCommit",
        WorkspaceOperation::InspectCheckoutStatus { .. } => "inspectCheckoutStatus",
        WorkspaceOperation::InspectArchivePreview {
            eligibility_only: true,
            ..
        } => "inspectArchivePreview:eligibility",
        WorkspaceOperation::InspectArchivePreview { .. } => "inspectArchivePreview",
        WorkspaceOperation::InspectReclaimable { .. } => "inspectReclaimable",
        WorkspaceOperation::ReclaimPaths { .. } => "reclaimPaths",
        WorkspaceOperation::InspectTaskScratch { .. } => "inspectTaskScratch",
        WorkspaceOperation::ReclaimTaskScratch { .. } => "reclaimTaskScratch",
        WorkspaceOperation::GenerateCommitMessage { .. } => "generateCommitMessage",
        WorkspaceOperation::GenerateSessionTitle { .. } => "generateSessionTitle",
        WorkspaceOperation::GenerateTerminalCommand { .. } => "generateTerminalCommand",
        WorkspaceOperation::Commit { .. } => "commit",
        WorkspaceOperation::Push { .. } => "push",
        WorkspaceOperation::PushBase { .. } => "pushBase",
        WorkspaceOperation::SyncBase { .. } => "syncBase",
        WorkspaceOperation::BasePushState { .. } => "basePushState",
        WorkspaceOperation::FetchUpstream { .. } => "fetchUpstream",
        WorkspaceOperation::InspectGitPanel { .. } => "inspectGitPanel",
        WorkspaceOperation::InspectTurnLand { .. } => "inspectTurnLand",
        WorkspaceOperation::StageFile { .. } => "stageFile",
        WorkspaceOperation::UnstageFile { .. } => "unstageFile",
        WorkspaceOperation::DiscardFile { .. } => "discardFile",
        WorkspaceOperation::ReadFileAtRef { .. } => "readFileAtRef",
        WorkspaceOperation::IgnoreFile { .. } => "ignoreFile",
        WorkspaceOperation::PullUpstream { .. } => "pullUpstream",
        WorkspaceOperation::AbortSync { .. } => "abortSync",
        WorkspaceOperation::Land { .. } => "land",
        WorkspaceOperation::RebaseOnto { .. } => "rebaseOnto",
        WorkspaceOperation::ListCommits { .. } => "listCommits",
        WorkspaceOperation::SearchCommits { .. } => "searchCommits",
        WorkspaceOperation::ListBaseCommits { .. } => "listBaseCommits",
        WorkspaceOperation::ListUpstreamCommits { .. } => "listUpstreamCommits",
        WorkspaceOperation::ResolveRemoteFile { .. } => "resolveRemoteFile",
        WorkspaceOperation::FileDiff { .. } => "fileDiff",
        WorkspaceOperation::CommitDiff { .. } => "commitDiff",
        WorkspaceOperation::CommitEntry { .. } => "commitEntry",
        WorkspaceOperation::ResolveReferenceWorkspace { .. } => "resolveReferenceWorkspace",
        WorkspaceOperation::ResolveReferenceFile { .. } => "resolveReferenceFile",
        WorkspaceOperation::QaDefaults { .. } => "qaDefaults",
        WorkspaceOperation::QaStart { .. } => "qaStart",
        WorkspaceOperation::QaFinish { .. } => "qaFinish",
        WorkspaceOperation::QaCheck { .. } => "qaCheck",
        WorkspaceOperation::QaPromote { .. } => "qaPromote",
        WorkspaceOperation::ReviewQueue { .. } => "reviewQueue",
        WorkspaceOperation::ReviewApprove { .. } => "reviewApprove",
        WorkspaceOperation::ReviewReject { .. } => "reviewReject",
        WorkspaceOperation::ReviewPromote { .. } => "reviewPromote",
        WorkspaceOperation::CaptureTurnStart { .. } => "captureTurnStart",
        WorkspaceOperation::CaptureTurn { .. } => "captureTurn",
        WorkspaceOperation::CaptureRef { .. } => "captureRef",
        WorkspaceOperation::CaptureCommittedRef { .. } => "captureCommittedRef",
        WorkspaceOperation::RestoreRef { .. } => "restoreRef",
        WorkspaceOperation::HasRef { .. } => "hasRef",
        WorkspaceOperation::SessionTurnRefs { .. } => "sessionTurnRefs",
        WorkspaceOperation::DeleteRef { .. } => "deleteRef",
        WorkspaceOperation::DeleteTurnRefsAfter { .. } => "deleteTurnRefsAfter",
        WorkspaceOperation::DeleteSessionRefs { .. } => "deleteSessionRefs",
        WorkspaceOperation::CopySessionRefs { .. } => "copySessionRefs",
        WorkspaceOperation::CollectReviewDiff { .. } => "collectReviewDiff",
        WorkspaceOperation::ListPullRequests { .. } => "listPullRequests",
        WorkspaceOperation::ResolveGitHubRepo { .. } => "resolveGitHubRepo",
        WorkspaceOperation::ListGitHubActivity { .. } => "listGitHubActivity",
        WorkspaceOperation::GetGitHubRelease { .. } => "getGitHubRelease",
        WorkspaceOperation::GetGitHubWorkflowRun { .. } => "getGitHubWorkflowRun",
        WorkspaceOperation::ListIssues { .. } => "listIssues",
        WorkspaceOperation::GetIssue { .. } => "getIssue",
        WorkspaceOperation::ListIssueTemplates { .. } => "listIssueTemplates",
        WorkspaceOperation::CreateIssue { .. } => "createIssue",
        WorkspaceOperation::ListRepoPullRequests { .. } => "listRepoPullRequests",
        WorkspaceOperation::GetPullRequest { .. } => "getPullRequest",
        WorkspaceOperation::PostWorkItemComment { .. } => "postWorkItemComment",
        WorkspaceOperation::FetchPullRequestHead { .. } => "fetchPullRequestHead",
        WorkspaceOperation::ListNotifications { .. } => "listNotifications",
        WorkspaceOperation::MarkNotificationRead { .. } => "markNotificationRead",
        WorkspaceOperation::MarkNotificationDone { .. } => "markNotificationDone",
        WorkspaceOperation::MarkRepoNotificationsRead { .. } => "markRepoNotificationsRead",
        WorkspaceOperation::MarkAllNotificationsRead => "markAllNotificationsRead",
    }
}

fn task_catalog_action(command: &Command) -> TaskCatalogAction {
    match command {
        Command::LoadTaskState => TaskCatalogAction::Load,
        Command::SaveTaskState { projects, .. } => TaskCatalogAction::Save {
            projects: projects.clone(),
        },
        Command::RemoveProject { project_id } => {
            TaskCatalogAction::RemoveProject {
                project_id: *project_id,
            }
        }
        Command::Boss { operation: waku_protocol::boss::BossOperation::Duo { .. }
            | waku_protocol::boss::BossOperation::Open { .. }
            | waku_protocol::boss::BossOperation::Counsel { .. }
            | waku_protocol::boss::BossOperation::Clear
            | waku_protocol::boss::BossOperation::Automation { .. }
            | waku_protocol::boss::BossOperation::Summon { .. }
            | waku_protocol::boss::BossOperation::CreatePlan { .. }
            | waku_protocol::boss::BossOperation::FinalizePlan { .. }
            | waku_protocol::boss::BossOperation::Control { .. }
            | waku_protocol::boss::BossOperation::ReportBlocker { .. }
            | waku_protocol::boss::BossOperation::Eval { .. }
            | waku_protocol::boss::BossOperation::Rename { .. } }
        | Command::ApplySidebarIntent { .. }
        | Command::UpdateTaskMetadata { .. }
        | Command::SwitchSessionProvider { .. }
        | Command::RemoveSession
        | Command::ForkSessionFromResponse { .. }
        | Command::RewindSessionToMessage { .. }
        // Agent commands mutate daemon-owned task state directly; attached
        // clients learn about the new task or prompt from the revision bump.
        | Command::AgentCreateSession { .. }
        | Command::AgentPrompt { .. }
        | Command::AgentRenameSelf { .. }
        | Command::AgentProposeArchive { .. }
        | Command::CancelQueuedPrompt { .. }
        | Command::SetDesktopQueuedPrompt { .. }
        // Renames the friend's delivery project, not just their card.
        | Command::SetFriendNickname { .. } => TaskCatalogAction::Changed,
        _ => TaskCatalogAction::None,
    }
}

fn send_dispatch_error(
    request_id: Uuid,
    session_id: Uuid,
    outgoing: RequestReplies,
    hub: &Arc<Hub>,
    message: String,
) {
    let error = RpcError {
        message,
        i18n: None,
        code: None,
    };
    if let Some(response) = dispatch_error_message(request_id, session_id, hub, error) {
        outgoing.send(response);
    }
}

fn dispatch_error_message(
    request_id: Uuid,
    session_id: Uuid,
    hub: &Arc<Hub>,
    error: RpcError,
) -> Option<ServerMessage> {
    if request_id.is_nil() {
        // Fire-and-forget commands have no response channel — the log is
        // the only place this failure can surface.
        eprintln!(
            "goddard-daemon: fire-and-forget command for session {session_id} failed to dispatch: {error}"
        );
        return None;
    }
    let outcome = hub
        .cached_response(request_id)
        .unwrap_or(ResponseOutcome::Error { error });
    hub.cache_response(request_id, outcome.clone());
    Some(ServerMessage::Response {
        request_id,
        outcome,
    })
}

fn retryable_io(error: &io::Error) -> bool {
    retryable_error(error)
}

fn retryable_error(error: &(dyn std::error::Error + 'static)) -> bool {
    if let Some(error) = error.downcast_ref::<io::Error>() {
        if matches!(
            error.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
        ) {
            return true;
        }
        #[cfg(unix)]
        if error.raw_os_error() == Some(libc::EAGAIN)
            || error.raw_os_error() == Some(libc::EWOULDBLOCK)
        {
            return true;
        }
    }
    error.source().is_some_and(retryable_error)
}

/// Recover the `requestId` a frame carried when its body failed to decode
/// as a `ClientMessage` — enough to answer the caller, nothing more. A nil
/// id marks a fire-and-forget request that nobody awaits.
fn undecodable_request_id(text: &str) -> Option<Uuid> {
    let value = serde_json::from_str::<serde_json::Value>(text).ok()?;
    let id = value.get("requestId")?.as_str()?;
    Uuid::parse_str(id).ok().filter(|id| !id.is_nil())
}

fn read_client_message(socket: &mut WebSocket<TcpStream>) -> anyhow::Result<ClientMessage> {
    loop {
        match socket.read()? {
            Message::Text(text) => return Ok(serde_json::from_str(text.as_ref())?),
            Message::Ping(_) => socket.flush()?,
            Message::Close(_) => bail!("client closed during daemon handshake"),
            _ => {}
        }
    }
}

// Check the complete JSON envelope, including escaping, before writing a
// frame. A response can fail independently of the shared connection.
fn write_server_message<S: io::Read + io::Write>(
    socket: &mut WebSocket<S>,
    message: &ServerMessage,
) -> anyhow::Result<()> {
    let text = serde_json::to_string(message)?;
    if text.len() > MAX_WIRE_MESSAGE_BYTES
        && let ServerMessage::Response { request_id, .. } = message
    {
        let error = RpcError {
            message: format!("Daemon response exceeds the {MAX_WIRE_MESSAGE_BYTES} byte limit"),
            code: Some(waku_protocol::RpcErrorCode::ResponseTooLarge),
            i18n: None,
        };
        return write_json(
            socket,
            &ServerMessage::Response {
                request_id: *request_id,
                outcome: ResponseOutcome::Error { error },
            },
        );
    }
    socket.send(Message::Text(text.into()))?;
    Ok(())
}

fn write_json<S: io::Read + io::Write, T: serde::Serialize>(
    socket: &mut WebSocket<S>,
    value: &T,
) -> anyhow::Result<()> {
    socket.send(Message::Text(serde_json::to_string(value)?.into()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn accept_loop_retries_after_descriptor_exhaustion() {
        let listener_shutdown = AtomicBool::new(false);
        let server_shutdown = AtomicBool::new(false);
        let mut warning = None;
        let mut attempts = 0;
        let started = std::time::Instant::now();
        let accepted = accept_with_descriptor_recovery(
            || {
                attempts += 1;
                if attempts == 1 {
                    Err(io::Error::from_raw_os_error(libc::EMFILE))
                } else {
                    Ok("accepted")
                }
            },
            &listener_shutdown,
            &server_shutdown,
            &mut warning,
        )
        .expect("a recovered accept should succeed");
        assert_eq!(accepted, Some("accepted"));
        assert_eq!(attempts, 2);
        assert!(started.elapsed() >= DESCRIPTOR_RECOVERY_INTERVAL);
    }

    #[cfg(unix)]
    #[test]
    fn accept_loop_exits_after_shutdown_during_descriptor_backoff() {
        let listener_shutdown = std::sync::Arc::new(AtomicBool::new(false));
        let server_shutdown = AtomicBool::new(false);
        let stop_after_backoff = std::sync::Arc::clone(&listener_shutdown);
        let shutdown_thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            stop_after_backoff.store(true, Ordering::Release);
        });
        let mut warning = None;
        let mut attempts = 0;
        let started = std::time::Instant::now();
        let accepted = accept_with_descriptor_recovery(
            || {
                attempts += 1;
                Err::<(), _>(io::Error::from_raw_os_error(libc::EMFILE))
            },
            &listener_shutdown,
            &server_shutdown,
            &mut warning,
        )
        .expect("shutdown should end descriptor recovery without a listener error");
        shutdown_thread.join().unwrap();
        assert_eq!(accepted, None);
        assert_eq!(attempts, 1, "shutdown must stop repeated accept attempts");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    fn test_job(label: &str, run: impl FnOnce() + Send + 'static) -> PoolJob {
        PoolJob {
            label: label.to_owned(),
            run: Box::new(move || {
                run();
                RequestTimingOutcome::Ok
            }),
            submission: None,
            admitted: None,
        }
    }

    #[test]
    fn independent_request_pool_rejects_work_after_its_queue_fills() {
        let pool = IndependentRequestPool::new("test", 1, 1);
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (queued_tx, queued_rx) = std::sync::mpsc::channel();
        pool.try_submit(test_job("blocking", move || {
            started_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        })).unwrap();
        started_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("the worker should start the first request");
        pool.try_submit(test_job("queued", move || queued_tx.send(()).unwrap()))
            .unwrap();

        assert!(matches!(
            pool.try_submit(test_job("overflow", || {})),
            Err(crossbeam_channel::TrySendError::Full(_))
        ));
        let health_pool = IndependentRequestPool::new("health-test", 1, 1);
        let (health_tx, health_rx) = std::sync::mpsc::channel();
        health_pool
            .try_submit(test_job("health", move || health_tx.send(()).unwrap()))
            .unwrap();
        health_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("health work has workers independent of the heavy pool");
        release_tx.send(()).unwrap();
        queued_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("the queued request should run after capacity frees");
    }

    #[test]
    fn lazy_request_pool_starts_once_for_concurrent_first_submissions() {
        let pool = IndependentRequestPool::lazy("lazy-start-test", 2, 2);
        let workers = || pool.stats.lock().workers;
        assert_eq!(workers(), 0);
        let (started_tx, started_rx) = crossbeam_channel::unbounded();
        let (release_tx, release_rx) = crossbeam_channel::unbounded();
        let gate = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                let started_tx = started_tx.clone();
                let release_rx = release_rx.clone();
                let pool = &pool;
                let gate = &gate;
                scope.spawn(move || {
                    gate.wait();
                    pool.try_submit(test_job("first", move || {
                        started_tx.send(()).unwrap();
                        let _ = release_rx.recv();
                    }))
                    .unwrap();
                });
            }
        });
        assert_eq!(workers(), 2);
        for _ in 0..2 {
            started_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        }
        for _ in 0..2 {
            release_tx.send(()).unwrap();
        }
    }

    #[test]
    fn telemetry_keeps_same_named_dispatchers_separate() {
        let older = IndependentRequestPool::new("replacement-stats-test", 1, 2);
        let current = IndependentRequestPool::new("replacement-stats-test", 1, 2);
        let (started, received) = crossbeam_channel::bounded(1);
        let (release, gate) = crossbeam_channel::bounded::<()>(1);
        let deferred = older.reserve_deferred(1).unwrap();
        older
            .try_submit(test_job("older-request", move || {
                started.send(()).unwrap();
                let _ = gate.recv();
            }))
            .unwrap();
        received.recv_timeout(Duration::from_secs(1)).unwrap();

        let snapshot = request_pool_snapshot();
        let sample = &snapshot[current.name];
        assert_eq!(sample.submits, 0);
        assert_eq!(sample.queued, 0);
        assert!(sample.active.is_empty());
        drop(deferred);
        assert_eq!(older.stats.lock().deferred, 0);
        release.send(()).unwrap();
    }

    #[test]
    fn telemetry_retains_final_counts_without_owning_the_worker_channel() {
        let name = "retired-worker-stats-test";
        let pool = IndependentRequestPool::new(name, 1, 3);
        let (started, received) = crossbeam_channel::bounded(1);
        let (release, gate) = crossbeam_channel::bounded::<()>(1);
        pool.try_submit(test_job("held-request", move || {
            started.send(()).unwrap();
            let _ = gate.recv();
        }))
        .unwrap();
        received.recv_timeout(Duration::from_secs(1)).unwrap();
        let (drained, completed) = crossbeam_channel::bounded(1);
        pool.try_submit(test_job("queued-request", move || drained.send(()).unwrap())).unwrap();

        let sender = Arc::downgrade(&pool.jobs);
        drop(pool);
        assert!(sender.upgrade().is_none());
        let snapshot = request_pool_snapshot();
        assert_eq!(snapshot[name].queue_capacity, 3);
        assert_eq!(snapshot[name].queued, 1);
        release.send(()).unwrap();
        completed.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(request_pool_snapshot()[name].queued, 0);
    }

    #[test]
    fn request_pool_submit_records_stats() {
        let pool = IndependentRequestPool::new("stats-test", 1, 4);
        let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        pool.submit(test_job("stats-blocking", move || {
            waku_base::request_timing::phase("test.wait", || {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            });
        }))
        .unwrap();
        started_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("the worker should start the first request");
        // The single worker is parked in the first job, so this submit
        // stays queued at snapshot time.
        pool.submit(test_job("stats-queued", || {})).unwrap();
        std::thread::sleep(SLOW_REQUEST);

        let snapshot = request_pool_snapshot();
        let stats = &snapshot["stats-test"];
        assert_eq!(stats.submits, 2);
        assert_eq!(stats.queued, 1);
        assert_eq!(stats.rejected, 0);
        assert_eq!(stats.workers, 1);
        assert_eq!(stats.queue_capacity, 4);
        assert!(stats.oldest_waiting_ms >= SLOW_REQUEST.as_millis() as u64);
        assert_eq!(stats.active[0].phase.as_deref(), Some("test.wait"));
        // The snapshot names what the pool holds: one job running, one
        // queued, each under its own command label.
        let running = &stats.commands["stats-blocking"];
        assert_eq!(running.running, 1);
        assert_eq!(running.queued, 0);
        let queued = &stats.commands["stats-queued"];
        assert_eq!(queued.running, 0);
        assert_eq!(queued.queued, 1);
        release_tx.send(()).unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let snapshot = request_pool_snapshot();
            let stats = &snapshot["stats-test"];
            if let [blocked, queued] = stats.recent_slow.as_slice() {
                assert_eq!(blocked.operation, "stats-blocking");
                assert_eq!(blocked.outcome, Some(RequestTimingOutcome::Ok));
                assert!(
                    blocked.completed_phases_ms["test.wait"] >= SLOW_REQUEST.as_millis() as u64
                );
                assert_eq!(queued.operation, "stats-queued");
                assert!(queued.queue_ms >= SLOW_REQUEST.as_millis() as u64);
                assert_eq!(stats.commands["stats-queued"].max_queue_ms, queued.queue_ms);
                assert_eq!(stats.oldest_waiting_ms, 0);
                break;
            }
            assert!(
                Instant::now() < deadline,
                "both slow requests should be retained"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn subprocess_heavy_classifier_keeps_health_checks_separate() {
        assert!(is_subprocess_heavy(&Command::ListProviderSessions {
            provider: ProviderKind::Codex,
            limit: 10,
        }));
        assert!(!is_subprocess_heavy(&Command::GetSettings));
        assert!(is_health_check(&Command::GetSettings));
        assert!(!is_health_check(&Command::LoadTaskState));
    }
    use crossbeam_channel::{RecvTimeoutError, bounded};
    use serde_json::json;
    use std::path::PathBuf;
    use waku_client::{DaemonClient, DaemonSupervisor};
    use waku_protocol::model::{AgentSession, ProviderKind};
    use waku_protocol::{DaemonSettings, WireDriverStartOptions};

    #[derive(Default)]
    struct TestBackend {
        runtimes: Mutex<HashMap<Uuid, Uuid>>,
    }

    impl Backend for TestBackend {
        fn handle(
            &self,
            request: Request,
            events: EventSink,
            _agent: Option<Uuid>,
        ) -> anyhow::Result<ResponsePayload> {
            let session_id = request.session_id;
            let runtime_id = request.runtime_id;
            match request.command {
                Command::Start { .. } => {
                    self.runtimes.lock().insert(session_id, runtime_id);
                    events.send(WireDriverEvent::new("connected", json!({})))?;
                    Ok(ResponsePayload::Started {
                        supports_steer: true,
                        supports_user_input_actions: false,
                    })
                }
                Command::AttachSession => Ok(ResponsePayload::SessionRuntime {
                    runtime_id: self.runtimes.lock().get(&session_id).copied(),
                    supports_steer: true,
                    supports_user_input_actions: false,
                }),
                Command::GetSettings => Ok(ResponsePayload::Settings {
                    settings: DaemonSettings::default(),
                }),
                Command::Prompt { prompt, .. } => {
                    events.send(WireDriverEvent::new("textDelta", json!(prompt)))?;
                    Ok(ResponsePayload::Ack)
                }
                Command::CloseSession => {
                    self.runtimes.lock().remove(&session_id);
                    Ok(ResponsePayload::Ack)
                }
                _ => Ok(ResponsePayload::Ack),
            }
        }
    }

    #[derive(Default)]
    struct TaskStateBackend {
        sessions: Mutex<Vec<AgentSession>>,
    }

    impl Backend for TaskStateBackend {
        fn handle(
            &self,
            request: Request,
            _events: EventSink,
            _agent: Option<Uuid>,
        ) -> anyhow::Result<ResponsePayload> {
            match request.command {
                Command::SaveTaskState { sessions, .. } => {
                    let mut stored = self.sessions.lock();
                    for session in sessions {
                        if let Some(existing) =
                            stored.iter_mut().find(|existing| existing.id == session.id)
                        {
                            *existing = session;
                        } else {
                            stored.push(session);
                        }
                    }
                    Ok(ResponsePayload::TaskStateSaved {
                        sessions: stored.clone(),
                    })
                }
                Command::LoadTaskState => Ok(ResponsePayload::TaskState {
                    projects: Vec::new(),
                    sessions: self.sessions.lock().clone(),
                    default_cwd: PathBuf::from("/tmp"),
                    projectless_root: Some(PathBuf::from("/tmp/.goddard/projects")),
                }),
                _ => Ok(ResponsePayload::Ack),
            }
        }
    }

    /// A pairing backend backed by the real service — requests flow
    /// through `request_blocking` and the test drives decisions through
    /// the same commands a connected client would.
    struct PairingBackend {
        pairing: Arc<waku_base::pairing::PairingService>,
    }

    impl Backend for PairingBackend {
        fn authenticate_paired(&self, token: &str) -> bool {
            self.pairing.authenticate(token)
        }

        fn request_pair(
            &self,
            device_name: &str,
            transport: &str,
        ) -> waku_base::pairing::PairReply {
            self.pairing.request_blocking(device_name, transport)
        }

        fn set_pairing_sink(&self, sink: PairingSink) {
            self.pairing.set_sink(sink);
        }

        fn daemon_name(&self) -> String {
            "testbox".into()
        }

        fn handle(
            &self,
            request: Request,
            _events: EventSink,
            _agent: Option<Uuid>,
        ) -> anyhow::Result<ResponsePayload> {
            match request.command {
                Command::GetPairing => Ok(ResponsePayload::Pairing {
                    state: self.pairing.state(),
                }),
                Command::RespondPairRequest { request_id, accept } => {
                    self.pairing.respond(request_id, accept)?;
                    Ok(ResponsePayload::Ack)
                }
                Command::RevokePairedClient { client_id } => {
                    self.pairing.revoke(client_id)?;
                    Ok(ResponsePayload::Ack)
                }
                _ => Ok(ResponsePayload::Ack),
            }
        }
    }

    struct PairingDir(PathBuf);
    impl Drop for PairingDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn pairing_backend() -> (PairingDir, Arc<PairingBackend>) {
        let dir = std::env::temp_dir().join(format!("waku-pairing-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        (
            PairingDir(dir.clone()),
            Arc::new(PairingBackend {
                pairing: Arc::new(waku_base::pairing::PairingService::new(
                    &dir,
                    "testbox".into(),
                )),
            }),
        )
    }

    fn pairing_server(backend: Arc<dyn Backend>) -> (std::net::SocketAddr, Arc<AtomicBool>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = shutdown.clone();
        std::thread::spawn(move || {
            serve(
                listener,
                "secret".into(),
                backend,
                server_shutdown,
                ServerOptions::default(),
            )
            .unwrap()
        });
        (address, shutdown)
    }

    /// Runs `pair` on a worker thread — the call blocks until a decision.
    fn pair_device(
        address: String,
        device: &'static str,
    ) -> std::thread::JoinHandle<anyhow::Result<waku_client::PairReply>> {
        std::thread::spawn(move || waku_client::pair(&address, device, Duration::from_secs(30)))
    }

    #[test]
    fn pair_request_waits_for_approval_then_connects() {
        let (_dir, backend) = pairing_backend();
        let (address, shutdown) = pairing_server(backend);
        let owner = DaemonClient::connect(&address.to_string(), "secret".into()).unwrap();
        let pairing_updates = owner.subscribe_pairing();

        let request = pair_device(address.to_string(), "phone");
        // The owner's pairing document shows the pending device; approving
        // it by command is what releases the token.
        let pending = loop {
            match pairing_updates
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
            {
                state if !state.pending.is_empty() => break state.pending[0].clone(),
                _ => continue,
            }
        };
        assert_eq!(pending.device_name, "phone");
        assert_eq!(pending.transport, "ws");
        owner
            .request(
                Uuid::nil(),
                Uuid::nil(),
                Command::RespondPairRequest {
                    request_id: pending.request_id,
                    accept: true,
                },
            )
            .unwrap();

        let waku_client::PairReply::Granted { token, daemon_name } =
            request.join().unwrap().unwrap()
        else {
            panic!("expected the pair request to be granted");
        };
        assert_eq!(daemon_name, "testbox");

        // The minted token authenticates like the bearer, as a full client.
        let paired = DaemonClient::connect(&address.to_string(), token.clone()).unwrap();
        assert!(matches!(
            paired
                .request(Uuid::nil(), Uuid::nil(), Command::GetPairing)
                .unwrap(),
            ResponsePayload::Pairing { .. }
        ));

        // Revoking it through the owner rejects the next connection.
        let client_id = paired
            .request(Uuid::nil(), Uuid::nil(), Command::GetPairing)
            .map(|payload| match payload {
                ResponsePayload::Pairing { state } => state.clients[0].client_id,
                _ => panic!("expected pairing state"),
            })
            .unwrap();
        owner
            .request(
                Uuid::nil(),
                Uuid::nil(),
                Command::RevokePairedClient { client_id },
            )
            .unwrap();
        assert!(DaemonClient::connect(&address.to_string(), token).is_err());

        paired.shutdown();
        owner.shutdown();
        shutdown.store(true, Ordering::Release);
    }

    #[test]
    fn declined_pair_request_gets_no_token() {
        let (_dir, backend) = pairing_backend();
        let (address, shutdown) = pairing_server(backend.clone());
        let owner = DaemonClient::connect(&address.to_string(), "secret".into()).unwrap();
        let pairing_updates = owner.subscribe_pairing();

        let request = pair_device(address.to_string(), "phone");
        let pending = loop {
            match pairing_updates
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
            {
                state if !state.pending.is_empty() => break state.pending[0].clone(),
                _ => continue,
            }
        };
        owner
            .request(
                Uuid::nil(),
                Uuid::nil(),
                Command::RespondPairRequest {
                    request_id: pending.request_id,
                    accept: false,
                },
            )
            .unwrap();

        assert!(matches!(
            request.join().unwrap().unwrap(),
            waku_client::PairReply::Declined { .. }
        ));
        // A decline is not a permission: the store stays empty.
        assert!(matches!(
            owner
                .request(Uuid::nil(), Uuid::nil(), Command::GetPairing)
                .unwrap(),
            ResponsePayload::Pairing { state } if state.clients.is_empty()
        ));

        owner.shutdown();
        shutdown.store(true, Ordering::Release);
    }

    #[test]
    fn task_state_revisions_notify_other_clients_only() {
        let hub = Hub::default();
        let (source_tx, source_rx) = unbounded();
        let source_id = hub.subscribe(&[], Subscriber::new(source_tx).0);
        let (observer_tx, observer_rx) = unbounded();
        hub.subscribe(&[], Subscriber::new(observer_tx).0);

        hub.task_state_changed(source_id);

        assert!(source_rx.try_recv().is_err());
        assert!(matches!(
            observer_rx.recv_timeout(Duration::from_secs(1)),
            Ok(ServerMessage::TaskStateChanged { revision: 1 })
        ));
    }

    /// A friend session feed subscribes through `session_stream`: it sees
    /// only its session's events, replays journal entries, and its drop
    /// unsubscribes without touching other subscribers.
    #[test]
    fn session_stream_filters_and_replays() {
        let hub = Arc::new(Hub::default());
        let session_a = Uuid::new_v4();
        let session_b = Uuid::new_v4();
        let runtime = Uuid::new_v4();
        let delta = |sequence| WireDriverEvent::new("textDelta", json!(sequence));

        hub.begin_runtime(session_a, runtime);
        hub.begin_runtime(session_b, runtime);
        hub.emit(session_a, runtime, delta(1), true);
        hub.emit(session_b, runtime, delta(1), true);

        let stream = hub.session_stream(session_a, None);
        let replayed = stream.events.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(matches!(
            replayed,
            ServerMessage::Event(SequencedEvent {
                session_id: got,
                sequence: 1,
                ..
            }) if got == session_a
        ));
        // session_b's event is not replayed to a filtered stream.
        assert!(stream.events.try_recv().is_err());

        hub.emit(session_b, runtime, delta(2), true);
        hub.emit(session_a, runtime, delta(2), true);
        let live = stream.events.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(matches!(
            live,
            ServerMessage::Event(SequencedEvent { sequence: 2, .. })
        ));
        assert!(stream.events.try_recv().is_err());
    }

    /// `emit_to` narrows a session event to one subscriber: sequenced like
    /// a normal emit but never journaled and unseen by other connections.
    /// A stale subscriber id or a dead runtime returns false so callers
    /// can fall back to the broadcast.
    #[test]
    fn emit_to_targets_one_subscriber_without_journaling() {
        let hub = Arc::new(Hub::default());
        let session = Uuid::new_v4();
        let runtime = Uuid::new_v4();
        let event = || WireDriverEvent::new("bossTerminalIntent", json!({"title": "t"}));

        hub.begin_runtime(session, runtime);
        let (target_tx, target_rx) = unbounded();
        let target = hub.subscribe(&[], Subscriber::new(target_tx).0);
        let (other_tx, other_rx) = unbounded();
        let other = hub.subscribe(&[], Subscriber::new(other_tx).0);

        assert!(hub.emit_to(session, runtime, event(), target));
        assert!(matches!(
            target_rx.recv_timeout(Duration::from_secs(1)),
            Ok(ServerMessage::Event(SequencedEvent { sequence: 1, .. }))
        ));
        assert!(other_rx.try_recv().is_err());

        hub.unsubscribe(target);
        assert!(!hub.emit_to(session, runtime, event(), target));
        assert!(!hub.emit_to(session, Uuid::new_v4(), event(), other));

        // The targeted event never journaled: a fresh filtered stream
        // replays nothing for it.
        let stream = hub.session_stream(session, None);
        assert!(stream.events.try_recv().is_err());
    }

    /// `emit_external` injects a friend's events under their own ids and
    /// sequences; `friend_session_closed` clears the runtime and
    /// broadcasts the close notice.
    #[test]
    fn friend_session_events_reach_subscribers() {
        let hub = Hub::default();
        let (tx, rx) = unbounded();
        hub.subscribe(&[], Subscriber::new(tx).0);

        let session_id = Uuid::new_v4();
        let runtime_id = Uuid::new_v4();
        let epoch = Uuid::new_v4();
        hub.emit_external(SequencedEvent {
            session_id,
            runtime_id,
            epoch,
            sequence: 7,
            event: WireDriverEvent::new("textDelta", json!("hi")),
        });
        match rx.recv_timeout(Duration::from_secs(1)).unwrap() {
            ServerMessage::Event(event) => {
                assert_eq!(event.session_id, session_id);
                assert_eq!(event.sequence, 7);
            }
            other => panic!("expected Event, got {other:?}"),
        }

        hub.friend_session_closed(session_id, true);
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            ServerMessage::FriendSessionClosed {
                session_id: got,
                revoked: true,
            } if got == session_id
        ));
        // The runtime was retired — another emit under it restarts the
        // journal rather than appending to a dead runtime's stream.
        hub.emit_external(SequencedEvent {
            session_id,
            runtime_id,
            epoch,
            sequence: 8,
            event: WireDriverEvent::new("textDelta", json!("late")),
        });
        match rx.recv_timeout(Duration::from_secs(1)).unwrap() {
            ServerMessage::Event(event) => assert_eq!(event.sequence, 8),
            other => panic!("expected Event, got {other:?}"),
        }
    }

    #[test]
    fn websocket_task_state_changes_reach_another_client() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = shutdown.clone();
        let server = std::thread::spawn(move || {
            serve(
                listener,
                "secret".into(),
                Arc::new(TaskStateBackend::default()),
                server_shutdown,
                ServerOptions {
                    allow_shutdown: true,
                    ..ServerOptions::default()
                },
            )
            .unwrap()
        });

        let source = DaemonClient::connect(&address.to_string(), "secret".into()).unwrap();
        let observer = DaemonClient::connect(&address.to_string(), "secret".into()).unwrap();
        let source_revisions = source.subscribe_task_state();
        let observer_revisions = observer.subscribe_task_state();
        // The handshake can finish before the server registers its subscriber.
        // Complete the observer's initial load before another client publishes.
        assert!(matches!(
            observer
                .request(Uuid::nil(), Uuid::nil(), Command::LoadTaskState)
                .unwrap(),
            ResponsePayload::TaskState { .. }
        ));
        let session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        let session_id = session.id;

        assert!(matches!(
            source
                .request(
                    Uuid::nil(),
                    Uuid::nil(),
                    Command::SaveTaskState {
                        projects: Vec::new(),
                        live_session_ids: vec![session_id],
                        sessions: vec![session],
                        session_tails: Vec::new(),
                    },
                )
                .unwrap(),
            ResponsePayload::TaskStateSaved { .. }
        ));
        assert_eq!(
            observer_revisions.recv_timeout(Duration::from_secs(1)),
            Ok(1)
        );
        assert!(source_revisions.try_recv().is_err());
        let ResponsePayload::TaskState { sessions, .. } = observer
            .request(Uuid::nil(), Uuid::nil(), Command::LoadTaskState)
            .unwrap()
        else {
            panic!("expected daemon task state");
        };
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, session_id);

        // Streaming checkpoints update transcript detail and `updated_at`,
        // but do not change anything rendered in another client's task
        // catalog. They must not trigger a list reload for every stream save.
        let mut checkpoint = sessions[0].clone();
        checkpoint.updated_at = checkpoint.updated_at.saturating_add(1);
        source
            .request(
                Uuid::nil(),
                Uuid::nil(),
                Command::SaveTaskState {
                    projects: Vec::new(),
                    live_session_ids: vec![session_id],
                    sessions: vec![checkpoint.clone()],
                    session_tails: Vec::new(),
                },
            )
            .unwrap();
        assert!(
            observer_revisions
                .recv_timeout(Duration::from_millis(100))
                .is_err()
        );

        // Sidebar grouping stamps are catalog fields too: an archive-only
        // save changes what another client's task list shows, so it bumps
        // even though no chat-visible column moved.
        checkpoint.archived_at = Some(checkpoint.updated_at);
        source
            .request(
                Uuid::nil(),
                Uuid::nil(),
                Command::SaveTaskState {
                    projects: Vec::new(),
                    live_session_ids: vec![session_id],
                    sessions: vec![checkpoint.clone()],
                    session_tails: Vec::new(),
                },
            )
            .unwrap();
        assert_eq!(
            observer_revisions.recv_timeout(Duration::from_secs(1)),
            Ok(2)
        );

        // Unarchiving bumps as well — the row reappears on other clients.
        checkpoint.archived_at = None;
        checkpoint.pinned_at = Some(checkpoint.updated_at);
        source
            .request(
                Uuid::nil(),
                Uuid::nil(),
                Command::SaveTaskState {
                    projects: Vec::new(),
                    live_session_ids: vec![session_id],
                    sessions: vec![checkpoint],
                    session_tails: Vec::new(),
                },
            )
            .unwrap();
        assert_eq!(
            observer_revisions.recv_timeout(Duration::from_secs(1)),
            Ok(3)
        );

        // Desktop persistence uses fire-and-forget notifications, while Web
        // uses requests. Both directions must wake the other application's
        // catalog without echoing back to the source connection.
        let second = AgentSession::new(Uuid::new_v4(), ProviderKind::Claude);
        let second_id = second.id;
        observer
            .notify(
                Uuid::nil(),
                Uuid::nil(),
                Command::SaveTaskState {
                    projects: Vec::new(),
                    live_session_ids: vec![session_id, second_id],
                    sessions: vec![second],
                    session_tails: Vec::new(),
                },
            )
            .unwrap();
        assert_eq!(source_revisions.recv_timeout(Duration::from_secs(1)), Ok(4));
        assert!(observer_revisions.try_recv().is_err());
        let ResponsePayload::TaskState { sessions, .. } = source
            .request(Uuid::nil(), Uuid::nil(), Command::LoadTaskState)
            .unwrap()
        else {
            panic!("expected daemon task state");
        };
        assert_eq!(sessions.len(), 2);
        assert!(sessions.iter().any(|session| session.id == second_id));

        source.shutdown();
        server.join().unwrap();
    }

    #[test]
    fn hello_reports_the_daemon_build_commit() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = shutdown.clone();
        let server = std::thread::spawn(move || {
            serve(
                listener,
                "secret".into(),
                Arc::new(TaskStateBackend::default()),
                server_shutdown,
                ServerOptions {
                    allow_shutdown: true,
                    build_commit: Some("abc1234".into()),
                    ..ServerOptions::default()
                },
            )
            .unwrap()
        });

        let client = DaemonClient::connect(&address.to_string(), "secret".into()).unwrap();
        assert_eq!(client.daemon_commit(), Some("abc1234"));
        assert_eq!(client.daemon_version(), env!("CARGO_PKG_VERSION"));

        client.shutdown();
        server.join().unwrap();
    }

    #[test]
    fn oversized_response_fails_only_its_request() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let server = std::thread::spawn(move || {
            let mut socket = tungstenite::accept(listener.accept().unwrap().0).unwrap();
            for (request_id, cursor) in [
                (
                    first,
                    Some(serde_json::Value::String(
                        "\n".repeat(MAX_WIRE_MESSAGE_BYTES / 2),
                    )),
                ),
                (second, None),
            ] {
                write_server_message(
                    &mut socket,
                    &ServerMessage::Response {
                        request_id,
                        outcome: ResponseOutcome::Ok {
                            payload: ResponsePayload::Cursor { cursor },
                        },
                    },
                )
                .unwrap();
            }
        });
        let stream = TcpStream::connect(address).unwrap();
        let (mut socket, _) = tungstenite::client(format!("ws://{address}/v1"), stream).unwrap();
        let mut receive = || {
            serde_json::from_str::<ServerMessage>(socket.read().unwrap().to_text().unwrap())
                .unwrap()
        };
        assert!(matches!(receive(), ServerMessage::Response {
            request_id, outcome: ResponseOutcome::Error { error }
        } if request_id == first && matches!(error.code, Some(waku_protocol::RpcErrorCode::ResponseTooLarge))));
        assert!(matches!(receive(), ServerMessage::Response {
            request_id, outcome: ResponseOutcome::Ok { .. }
        } if request_id == second));
        server.join().unwrap();
    }

    #[test]
    fn undecodable_requests_are_answered_with_an_error() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = shutdown.clone();
        let server = std::thread::spawn(move || {
            serve(
                listener,
                "secret".into(),
                Arc::new(TestBackend::default()),
                server_shutdown,
                ServerOptions::default(),
            )
            .unwrap()
        });
        // Speak the wire protocol by hand so the request can carry a
        // command this daemon cannot decode — the shape a rebuilt
        // `goddard-agent` sends a daemon that predates its `boss`
        // operations. The caller still owns a request id and must not be
        // left waiting out its response timeout.
        let stream = TcpStream::connect(address).unwrap();
        let (mut socket, _) = tungstenite::client(format!("ws://{address}/v1"), stream).unwrap();
        write_json(
            &mut socket,
            &ClientMessage::Hello {
                protocol_version: PROTOCOL_VERSION,
                token: "secret".into(),
                client_id: Uuid::new_v4(),
                resume_from: Vec::new(),
            },
        )
        .unwrap();
        let request_id = Uuid::new_v4();
        write_json(
            &mut socket,
            &json!({
                "type": "request",
                "requestId": request_id,
                "sessionId": Uuid::nil(),
                "runtimeId": Uuid::nil(),
                "command": {
                    "type": "boss",
                    "operation": {"type": "anOperationThisDaemonPredates"},
                },
            }),
        )
        .unwrap();
        // A request with a nil id is fire-and-forget and gets no answer;
        // sending one before the malformed request also proves the daemon
        // does not answer it.
        write_json(
            &mut socket,
            &json!({
                "type": "request",
                "requestId": Uuid::nil(),
                "sessionId": Uuid::nil(),
                "runtimeId": Uuid::nil(),
                "command": {
                    "type": "boss",
                    "operation": {"type": "anOperationThisDaemonPredates"},
                },
            }),
        )
        .unwrap();
        socket
            .get_mut()
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut responses = Vec::new();
        loop {
            match socket.read() {
                Ok(Message::Text(text)) => {
                    if let Ok(ServerMessage::Response {
                        request_id: id,
                        outcome,
                    }) = serde_json::from_str(text.as_ref())
                    {
                        responses.push((id, outcome));
                        if id == request_id {
                            break;
                        }
                    }
                }
                other => {
                    panic!("connection died before the error response arrived: {other:?}")
                }
            }
        }
        match responses.as_slice() {
            [(id, ResponseOutcome::Error { error })] => {
                assert_eq!(id, &request_id);
                assert!(error.message.contains("could not decode"), "{error:?}");
            }
            other => panic!("expected one error response, got {other:?}"),
        }
        shutdown.store(true, Ordering::Release);
        server.join().unwrap();
    }

    #[test]
    fn websocket_round_trip_sequences_provider_events() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = shutdown.clone();
        let server = std::thread::spawn(move || {
            serve(
                listener,
                "secret".into(),
                Arc::new(TestBackend::default()),
                server_shutdown,
                ServerOptions {
                    allow_shutdown: true,
                    ..ServerOptions::default()
                },
            )
            .unwrap()
        });

        assert!(
            DaemonClient::connect(&address.to_string(), "wrong-secret".into()).is_err(),
            "the server must reject a client before it can issue requests"
        );
        let client = DaemonClient::connect(&address.to_string(), "secret".into()).unwrap();
        let session_id = Uuid::new_v4();
        let runtime_id = Uuid::new_v4();
        let response = client
            .request(
                session_id,
                runtime_id,
                Command::Start {
                    options: WireDriverStartOptions {
                        provider: "codex".into(),
                        binary: PathBuf::from("codex"),
                        cwd: PathBuf::from("."),
                        mode: "fullAccess".into(),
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
            )
            .unwrap();
        assert!(matches!(
            response,
            ResponsePayload::Started {
                supports_steer: true,
                ..
            }
        ));
        // Start can emit before a refreshed app discovers and subscribes to
        // the daemon-owned runtime. The client must retain that replay.
        let events = client.subscribe(session_id, runtime_id);
        let event = events.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(event.runtime_id, runtime_id);
        assert_eq!(event.sequence, 1);
        assert_eq!(event.event.kind, "connected");

        client.shutdown();
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(1)),
            Err(RecvTimeoutError::Disconnected)
        ));
        server.join().unwrap();
    }

    #[test]
    fn server_replies_to_the_websocket_closing_handshake() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = shutdown.clone();
        let server = std::thread::spawn(move || {
            serve(
                listener,
                "secret".into(),
                Arc::new(TestBackend::default()),
                server_shutdown,
                ServerOptions::default(),
            )
            .unwrap()
        });
        let stream = TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (mut socket, _) = tungstenite::client(format!("ws://{address}/v1"), stream).unwrap();
        write_json(
            &mut socket,
            &ClientMessage::Hello {
                protocol_version: PROTOCOL_VERSION,
                token: "secret".into(),
                client_id: Uuid::new_v4(),
                resume_from: vec![],
            },
        )
        .unwrap();
        assert!(matches!(socket.read(), Ok(Message::Text(_))));
        socket.close(None).unwrap();
        let closing_reply = socket.read();
        shutdown.store(true, Ordering::Release);
        server.join().unwrap();
        assert!(
            matches!(closing_reply, Ok(Message::Close(_))),
            "daemon dropped TCP without replying to Close: {closing_reply:?}"
        );
    }

    #[test]
    fn remote_transport_failure_releases_its_subscription_and_terminal_ownership() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let hub = Arc::new(Hub::default());
        let dispatcher = Arc::new(RequestDispatcher::new(
            Arc::new(TestBackend::default()),
            hub.clone(),
        ));
        let server_hub = hub.clone();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            handle_connection(
                stream,
                "secret",
                dispatcher,
                server_hub,
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicBool::new(false)),
                &ServerOptions::default(),
            )
        });
        let stream = TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (mut socket, _) = tungstenite::client(format!("ws://{address}/v1"), stream).unwrap();
        write_json(
            &mut socket,
            &ClientMessage::Hello {
                protocol_version: PROTOCOL_VERSION,
                token: "secret".into(),
                client_id: Uuid::new_v4(),
                resume_from: Vec::new(),
            },
        )
        .unwrap();
        assert!(matches!(socket.read(), Ok(Message::Text(_))));
        // Round-trip a request as a barrier: the hello reply precedes the
        // subscriber registration, so it alone cannot prove we are attached.
        write_json(
            &mut socket,
            &ClientMessage::Request(Request {
                request_id: Uuid::new_v4(),
                session_id: Uuid::nil(),
                runtime_id: Uuid::nil(),
                command: Command::GetSettings,
            }),
        )
        .unwrap();
        assert!(matches!(socket.read(), Ok(Message::Text(_))));
        let subscriber_id = {
            let state = hub.state.lock();
            assert_eq!(state.subscribers.len(), 1);
            *state.subscribers.keys().next().unwrap()
        };
        let terminal = Uuid::new_v4();
        hub.claim_terminal(terminal, Uuid::new_v4(), subscriber_id, Vec::new());
        assert_eq!(hub.terminal_owner(terminal), Some(subscriber_id));
        // A lost network connection has no WebSocket closing handshake.
        drop(socket);
        assert!(server.join().unwrap().is_err());
        assert!(
            hub.state.lock().subscribers.is_empty(),
            "dead transport retained a subscriber"
        );
        assert_eq!(
            hub.terminal_owner(terminal),
            None,
            "dead transport still owns the terminal"
        );
    }

    #[test]
    fn task_views_filter_hidden_transcripts_without_filtering_controls_or_other_clients() {
        let hub = Arc::new(Hub::default());
        let session = Uuid::new_v4();
        let runtime = Uuid::new_v4();
        hub.begin_runtime(session, runtime);
        let (tx, filtered) = bounded(128);
        let filtered_id = hub.subscribe(&[], Subscriber::new(tx).0);
        let (tx, legacy) = bounded(128);
        hub.subscribe(&[], Subscriber::new(tx).0);
        let sink = hub
            .event_sink(session, runtime)
            .with_source_subscriber(filtered_id);
        assert!(sink.set_task_view(false, 1, Default::default()));
        for _ in 0..50 {
            sink.send_ephemeral(WireDriverEvent::new("textDelta", "hidden".into()))
                .unwrap();
        }
        sink.send(WireDriverEvent::new(
            "permission",
            serde_json::json!({"requestId":"ask"}),
        ))
        .unwrap();
        assert!(
            matches!(filtered.try_recv().unwrap(), ServerMessage::Event(e) if e.event.kind == "permission")
        );
        assert!(filtered.try_recv().is_err());
        assert_eq!(legacy.try_iter().count(), 51);

        assert!(sink.set_task_view(true, 3, Default::default()));
        // A delayed hide from rapid navigation cannot cancel the newer view.
        assert!(!sink.set_task_view(false, 2, Default::default()));
        assert!(sink.observes_task_detail());
        sink.send_ephemeral(WireDriverEvent::new("textDelta", "visible".into()))
            .unwrap();
        assert!(
            matches!(filtered.try_recv().unwrap(), ServerMessage::Event(e) if e.event.payload == "visible")
        );
        assert!(sink.set_task_view(false, 4, Default::default()));
        assert!(!sink.observes_task_detail());
        sink.send_ephemeral(WireDriverEvent::new("reasoningDelta", "hidden".into()))
            .unwrap();
        sink.send(WireDriverEvent::new(
            "turnFinished",
            serde_json::Value::Null,
        ))
        .unwrap();
        assert!(
            matches!(filtered.try_recv().unwrap(), ServerMessage::Event(e) if e.event.kind == "turnFinished")
        );
        assert!(filtered.try_recv().is_err());
        assert_eq!(
            hub.state.lock().active_runtimes.get(&session),
            Some(&runtime)
        );
        // Producer count and token volume do not consume the hidden viewer's
        // queue; only their semantic completion edges are delivered.
        for _ in 0..50 {
            let session = Uuid::new_v4();
            let runtime = Uuid::new_v4();
            hub.begin_runtime(session, runtime);
            let producer = hub.event_sink(session, runtime);
            for _ in 0..20 {
                producer
                    .send_ephemeral(WireDriverEvent::new("textDelta", "hidden".into()))
                    .unwrap();
            }
            producer
                .send(WireDriverEvent::new(
                    "turnFinished",
                    serde_json::Value::Null,
                ))
                .unwrap();
        }
        let messages: Vec<_> = filtered.try_iter().collect();
        assert_eq!(messages.len(), 50);
        assert!(messages.iter().all(|message| matches!(message, ServerMessage::Event(event) if event.event.kind == "turnFinished")));
        hub.emit_external(SequencedEvent {
            session_id: Uuid::new_v4(),
            runtime_id: Uuid::new_v4(),
            epoch: Uuid::new_v4(),
            sequence: 1,
            event: WireDriverEvent::new("textDelta", "friend feed".into()),
        });
        assert!(
            matches!(filtered.try_recv().unwrap(), ServerMessage::Event(event) if event.event.payload == "friend feed")
        );
    }

    #[test]
    fn task_views_settlement_snapshots_are_live_only_and_only_for_hidden_observers() {
        let hub = Arc::new(Hub::default());
        let session = Uuid::new_v4();
        let runtime = Uuid::new_v4();
        hub.begin_runtime(session, runtime);
        let (tx, hidden) = bounded(8);
        let subscriber = hub.subscribe(&[], Subscriber::new(tx).0);
        let (tx, legacy) = bounded(8);
        hub.subscribe(&[], Subscriber::new(tx).0);
        let sink = hub
            .event_sink(session, runtime)
            .with_source_subscriber(subscriber);
        sink.set_task_view(false, 1, Default::default());
        assert!(sink.needs_settlement_snapshot());
        sink.send(WireDriverEvent::new(
            "turnFinished",
            serde_json::json!({"success":true,"taskSnapshot":{"messages":["one-shot output"]}}),
        ))
        .unwrap();
        let ServerMessage::Event(event) = hidden.try_recv().unwrap() else {
            panic!("expected settlement")
        };
        assert!(event.event.payload.get("taskSnapshot").is_some());
        let ServerMessage::Event(event) = legacy.try_recv().unwrap() else {
            panic!("expected legacy settlement")
        };
        assert!(event.event.payload.get("taskSnapshot").is_none());
        assert!(
            hub.state
                .lock()
                .journal
                .get(&(session, runtime))
                .unwrap()
                .back()
                .unwrap()
                .event
                .payload
                .get("taskSnapshot")
                .is_none()
        );
        sink.set_task_view(true, 2, Default::default());
        assert!(!sink.needs_settlement_snapshot());
    }

    #[test]
    fn task_views_restore_bounded_hidden_process_output_without_streaming_it() {
        use waku_protocol::model::{
            BackgroundWorkEvent, BackgroundWorkItem, BackgroundWorkKind, BackgroundWorkStatus,
        };
        let hub = Arc::new(Hub::default());
        let session = Uuid::new_v4();
        let runtime = Uuid::new_v4();
        hub.begin_runtime(session, runtime);
        let (tx, messages) = bounded(128);
        let subscriber = hub.subscribe(&[], Subscriber::new(tx).0);
        let sink = hub
            .event_sink(session, runtime)
            .with_source_subscriber(subscriber);
        sink.set_task_view(false, 1, Default::default());
        let mut item = BackgroundWorkItem::new(
            BackgroundWorkKind::Process,
            "process",
            "shell",
            BackgroundWorkStatus::Running,
        );
        item.output = Some("initial log".into());
        let key = item.key.clone();
        sink.send(
            event_to_wire(DriverEvent::BackgroundWork(BackgroundWorkEvent::Upsert(
                item,
            )))
            .unwrap(),
        )
        .unwrap();
        let ServerMessage::Event(metadata) = messages.try_recv().unwrap() else {
            panic!("expected metadata")
        };
        assert!(metadata.event.payload["output"].is_null());
        sink.send_ephemeral(
            event_to_wire(DriverEvent::BackgroundWork(
                BackgroundWorkEvent::OutputDelta {
                    key,
                    delta: "界".repeat(100_000),
                },
            ))
            .unwrap(),
        )
        .unwrap();
        assert!(messages.try_recv().is_err());
        sink.set_task_view(true, 2, Default::default());
        sink.restore_task_output().unwrap();
        let ServerMessage::Event(restored) = messages.try_recv().unwrap() else {
            panic!("expected output snapshot")
        };
        let DriverEvent::BackgroundWork(BackgroundWorkEvent::Upsert(item)) =
            waku_protocol::event_from_wire(restored.event).unwrap()
        else {
            panic!("expected process")
        };
        assert!(item.output_truncated);
        assert!(item.output.as_ref().unwrap().len() <= 64 * 1024);
        assert!(item.output.unwrap().ends_with('界'));
    }

    #[test]
    fn late_client_attaches_to_replay_and_live_runtime_events() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = shutdown.clone();
        let server = std::thread::spawn(move || {
            serve(
                listener,
                "secret".into(),
                Arc::new(TestBackend::default()),
                server_shutdown,
                ServerOptions {
                    allow_shutdown: true,
                    ..ServerOptions::default()
                },
            )
            .unwrap()
        });

        let source = DaemonClient::connect(&address.to_string(), "secret".into()).unwrap();
        let session_id = Uuid::new_v4();
        let runtime_id = Uuid::new_v4();
        let source_events = source.subscribe(session_id, runtime_id);
        source
            .request(
                session_id,
                runtime_id,
                Command::Start {
                    options: WireDriverStartOptions {
                        provider: "codex".into(),
                        binary: PathBuf::from("codex"),
                        cwd: PathBuf::from("."),
                        mode: "fullAccess".into(),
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
            )
            .unwrap();
        assert_eq!(
            source_events
                .recv_timeout(Duration::from_secs(1))
                .unwrap()
                .event
                .kind,
            "connected"
        );

        let late = DaemonClient::connect(&address.to_string(), "secret".into()).unwrap();
        assert!(matches!(
            late.request(session_id, Uuid::nil(), Command::AttachSession)
                .unwrap(),
            ResponsePayload::SessionRuntime {
                runtime_id: Some(attached),
                supports_steer: true,
                ..
            } if attached == runtime_id
        ));
        let late_events = late.subscribe(session_id, runtime_id);
        let replayed = late_events.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(replayed.sequence, 1);
        assert_eq!(replayed.event.kind, "connected");

        source
            .request(
                session_id,
                runtime_id,
                Command::Prompt {
                    runtime_mode: None,
                    prompt: "streamed from the first client".into(),
                    turn_id: None,
                    message_id: None,
                    hidden: false,
                    attachments: Vec::new(),
                },
            )
            .unwrap();
        for events in [&source_events, &late_events] {
            let live = events.recv_timeout(Duration::from_secs(1)).unwrap();
            assert_eq!(live.sequence, 2);
            assert_eq!(live.event.kind, "textDelta");
            assert_eq!(live.event.payload, json!("streamed from the first client"));
        }

        source
            .request(session_id, runtime_id, Command::CloseSession)
            .unwrap();
        let after_close = DaemonClient::connect(&address.to_string(), "secret".into()).unwrap();
        assert!(matches!(
            after_close
                .request(session_id, Uuid::nil(), Command::AttachSession)
                .unwrap(),
            ResponsePayload::SessionRuntime {
                runtime_id: None,
                supports_steer: true,
                ..
            }
        ));
        let stale_events = after_close.subscribe(session_id, runtime_id);
        assert!(
            stale_events
                .recv_timeout(Duration::from_millis(100))
                .is_err(),
            "an explicitly closed runtime must not replay into future clients"
        );

        source.shutdown();
        server.join().unwrap();
    }

    #[test]
    fn remote_supervisor_reconnects_without_losing_the_daemon_runtime() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        // Keep the address reserved between servers. If the first listener is
        // dropped before the replacement binds, a parallel test can claim the
        // newly freed ephemeral port and make this test fail with AddrInUse.
        let replacement_listener = listener.try_clone().unwrap();
        let address = listener.local_addr().unwrap();
        let backend = Arc::new(TestBackend::default());
        let first_shutdown = Arc::new(AtomicBool::new(false));
        let first_server = {
            let backend = backend.clone();
            let shutdown = first_shutdown.clone();
            std::thread::spawn(move || {
                serve(
                    listener,
                    "secret".into(),
                    backend,
                    shutdown,
                    ServerOptions::default(),
                )
                .unwrap()
            })
        };

        let supervisor = DaemonSupervisor::connect(&address.to_string(), "secret".into()).unwrap();
        let clients = supervisor.subscribe_clients();
        let initial = clients.recv_timeout(Duration::from_secs(1)).unwrap();
        let session_id = Uuid::new_v4();
        let runtime_id = Uuid::new_v4();
        initial
            .request(
                session_id,
                runtime_id,
                Command::Start {
                    options: WireDriverStartOptions {
                        provider: "codex".into(),
                        binary: PathBuf::from("codex"),
                        cwd: PathBuf::from("."),
                        mode: "fullAccess".into(),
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
            )
            .unwrap();

        first_shutdown.store(true, Ordering::Release);
        first_server.join().unwrap();

        let second_shutdown = Arc::new(AtomicBool::new(false));
        let second_server = {
            let backend = backend.clone();
            let shutdown = second_shutdown.clone();
            std::thread::spawn(move || {
                serve(
                    replacement_listener,
                    "secret".into(),
                    backend,
                    shutdown,
                    ServerOptions::default(),
                )
                .unwrap()
            })
        };

        let replacement = clients.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(!initial.same_connection(&replacement));
        assert!(matches!(
            replacement
                .request(session_id, Uuid::nil(), Command::AttachSession)
                .unwrap(),
            ResponsePayload::SessionRuntime {
                runtime_id: Some(attached),
                supports_steer: true,
                ..
            } if attached == runtime_id
        ));

        second_shutdown.store(true, Ordering::Release);
        second_server.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn dropping_an_idle_terminal_does_not_wait_for_output() {
        let root = std::env::temp_dir().join(format!("waku-terminal-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let hub = Arc::new(Hub::default());
        let terminal = waku_exec::terminal::DaemonTerminal::open_with_shell(
            &root,
            80,
            24,
            hub.event_sink(Uuid::new_v4(), Uuid::new_v4()),
            alacritty_terminal::tty::Shell::new(
                "/bin/sh".into(),
                vec!["-c".into(), "while IFS= read -r line; do :; done".into()],
            ),
        )
        .unwrap();
        let (dropped, finished) = bounded(1);
        std::thread::spawn(move || {
            drop(terminal);
            let _ = dropped.send(());
        });

        assert!(
            finished.recv_timeout(Duration::from_secs(3)).is_ok(),
            "dropping an idle daemon terminal blocked on its output reader"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn nil_request_ids_execute_without_responses_or_cache_entries() {
        let (outgoing, responses) = unbounded();
        let hub = Arc::new(Hub::default());
        let handled = handle_request(
            Request {
                request_id: Uuid::nil(),
                session_id: Uuid::nil(),
                runtime_id: Uuid::nil(),
                command: Command::GetSettings,
            },
            RequestReplies::detached(outgoing),
            0,
            None,
            Arc::new(TestBackend::default()),
            hub.clone(),
        );

        assert!(handled.executed);
        assert!(matches!(handled.outcome, ResponseOutcome::Ok { .. }));
        assert!(responses.try_recv().is_err());
        assert!(hub.cached_response(Uuid::nil()).is_none());
    }

    #[test]
    fn browser_origins_are_denied_unless_explicitly_allowed() {
        let request = HandshakeRequest::builder()
            .uri("/v1")
            .header(ORIGIN, "https://app.waku.test")
            .body(())
            .unwrap();
        let response = HandshakeResponse::new(());
        assert_eq!(
            validate_handshake(&request, response, &HashSet::new())
                .unwrap_err()
                .status(),
            StatusCode::FORBIDDEN
        );

        let allowed = HashSet::from(["https://app.waku.test".to_owned()]);
        assert!(validate_handshake(&request, HandshakeResponse::new(()), &allowed).is_ok());
        let native = HandshakeRequest::builder().uri("/v1").body(()).unwrap();
        assert!(validate_handshake(&native, HandshakeResponse::new(()), &HashSet::new()).is_ok());

        let react_native = HandshakeRequest::builder()
            .uri("/v1")
            .header(ORIGIN, "http://192.168.0.114:34125")
            .header(NATIVE_CLIENT_HEADER, NATIVE_CLIENT_HEADER_VALUE)
            .body(())
            .unwrap();
        assert!(
            validate_handshake(&react_native, HandshakeResponse::new(()), &HashSet::new()).is_ok()
        );

        let forged_native = HandshakeRequest::builder()
            .uri("/v1")
            .header(ORIGIN, "https://attacker.example")
            .header(NATIVE_CLIENT_HEADER, "browser")
            .body(())
            .unwrap();
        assert_eq!(
            validate_handshake(&forged_native, HandshakeResponse::new(()), &HashSet::new())
                .unwrap_err()
                .status(),
            StatusCode::FORBIDDEN
        );
    }

    #[test]
    fn daemon_tokens_require_an_exact_match() {
        assert!(token_matches("secret", "secret"));
        assert!(!token_matches("secret", "Secret"));
        assert!(!token_matches("secret", "secret-extra"));
    }

    #[test]
    fn replaced_runtime_ignores_late_events_from_the_old_generation() {
        let hub = Arc::new(Hub::default());
        let session_id = Uuid::new_v4();
        let old_runtime_id = Uuid::new_v4();
        let new_runtime_id = Uuid::new_v4();
        let (outgoing, events) = unbounded();
        hub.subscribe(&[], Subscriber::new(outgoing).0);

        hub.begin_runtime(session_id, old_runtime_id);
        let old_sink = hub.event_sink(session_id, old_runtime_id);
        old_sink
            .send(WireDriverEvent::new("old", serde_json::Value::Null))
            .unwrap();
        assert!(matches!(
            events.recv().unwrap(),
            ServerMessage::Event(event) if event.runtime_id == old_runtime_id
        ));

        hub.begin_runtime(session_id, new_runtime_id);
        let ServerMessage::Event(ended) = events.recv().unwrap() else {
            panic!("expected the replaced runtime's exit");
        };
        assert_eq!(ended.runtime_id, old_runtime_id);
        assert_eq!(ended.event.kind, "processExited");
        old_sink
            .send(WireDriverEvent::new("stale", serde_json::Value::Null))
            .unwrap();
        hub.event_sink(session_id, new_runtime_id)
            .send(WireDriverEvent::new("new", serde_json::Value::Null))
            .unwrap();

        let ServerMessage::Event(event) = events.recv().unwrap() else {
            panic!("expected a daemon event");
        };
        assert_eq!(event.runtime_id, new_runtime_id);
        assert_eq!(event.sequence, 1);
        assert_eq!(event.event.kind, "new");
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn replay_cursor_from_an_old_daemon_epoch_does_not_hide_new_events() {
        let hub = Arc::new(Hub::default());
        let session_id = Uuid::new_v4();
        let runtime_id = Uuid::new_v4();
        hub.begin_runtime(session_id, runtime_id);
        hub.event_sink(session_id, runtime_id)
            .send(WireDriverEvent::new("new-daemon", serde_json::Value::Null))
            .unwrap();

        let (outgoing, events) = unbounded();
        hub.subscribe(
            &[ReplayCursor {
                session_id,
                runtime_id,
                epoch: Uuid::nil(),
                sequence: u64::MAX,
            }],
            Subscriber::new(outgoing).0,
        );

        let ServerMessage::Event(event) = events.recv().unwrap() else {
            panic!("expected the new daemon event to replay");
        };
        assert_eq!(event.epoch, hub.epoch);
        assert_eq!(event.sequence, 1);
    }

    #[test]
    fn subscriber_that_cannot_keep_up_is_kicked_and_removed() {
        let hub = Arc::new(Hub::default());
        let session_id = Uuid::new_v4();
        let runtime_id = Uuid::new_v4();
        // Capacity one and no drainer: the second queued message overflows.
        let (outgoing, events) = bounded(1);
        let (subscriber, kicked) = Subscriber::new(outgoing);
        hub.subscribe(&[], subscriber);
        hub.begin_runtime(session_id, runtime_id);
        let sink = hub.event_sink(session_id, runtime_id);

        sink.send(WireDriverEvent::new("one", serde_json::Value::Null))
            .unwrap();
        // Nobody drains, so a second queued message overflows: the subscriber
        // is dropped from the hub and its connection is told to close.
        sink.send(WireDriverEvent::new("two", serde_json::Value::Null))
            .unwrap();
        assert!(kicked.try_recv().is_ok());

        assert!(matches!(
            events.try_recv(),
            Ok(ServerMessage::Event(event)) if event.event.kind == "one"
        ));
        assert!(events.try_recv().is_err());
        sink.send(WireDriverEvent::new("three", serde_json::Value::Null))
            .unwrap();
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn a_retired_runtime_tells_attached_clients_it_ended() {
        let hub = Arc::new(Hub::default());
        let session_id = Uuid::new_v4();
        let runtime_id = Uuid::new_v4();
        let (outgoing, events) = bounded(4);
        hub.subscribe(&[], Subscriber::new(outgoing).0);
        hub.begin_runtime(session_id, runtime_id);
        let sink = hub.event_sink(session_id, runtime_id);

        // Idle eviction's order: the ended signal must go out before the
        // hub retires routing — afterwards emit drops it as stale.
        sink.notify_runtime_ended();
        sink.end_session_runtime();

        let ServerMessage::Event(event) = events.recv().unwrap() else {
            panic!("expected the runtime-ended event to reach the client");
        };
        assert_eq!(event.session_id, session_id);
        assert_eq!(event.runtime_id, runtime_id);
        assert_eq!(event.event.kind, "processExited");
        // Nothing lingers to replay: a reconnecting client learns the
        // runtime is gone from its attach response, not a stale entry.
        assert_eq!(sink.journaled_event_count(session_id), 0);
    }

    #[test]
    fn response_cache_evicts_oversized_and_byte_budget_exceeding_outcomes() {
        let hub = Hub::default();
        let oversized_id = Uuid::new_v4();
        let oversized = ResponseOutcome::Ok {
            payload: ResponsePayload::Cursor {
                cursor: Some(serde_json::Value::String(
                    "x".repeat(MAX_CACHED_RESPONSE_BYTES + 1),
                )),
            },
        };
        hub.cache_response(oversized_id, oversized);
        // A single outcome larger than the whole byte budget is never
        // retained; retrying the request runs it again instead of pinning a
        // >64 MB payload in daemon memory.
        assert!(hub.cached_response(oversized_id).is_none());

        let kept_id = Uuid::new_v4();
        hub.cache_response(
            kept_id,
            ResponseOutcome::Ok {
                payload: ResponsePayload::Ack,
            },
        );
        assert!(hub.cached_response(kept_id).is_some());
        assert!(hub.cached_response(oversized_id).is_none());
    }

    #[test]
    fn navigation_reply_outruns_bulk_replay_without_losing_events() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let hub = Arc::new(Hub::default());
        let session_id = Uuid::new_v4();
        let runtime_id = Uuid::new_v4();
        hub.begin_runtime(session_id, runtime_id);
        let event_count = MAX_REPLAY_EVENTS_PER_SESSION;
        let text = "x".repeat(8192);
        for _ in 0..event_count {
            hub.emit(
                session_id,
                runtime_id,
                WireDriverEvent::new("textDelta", serde_json::json!({ "text": text })),
                true,
            );
        }
        let dispatcher = Arc::new(RequestDispatcher::new(
            Arc::new(TestBackend::default()),
            hub.clone(),
        ));
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = shutdown.clone();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            handle_connection(
                stream,
                "secret",
                dispatcher,
                hub,
                server_shutdown.clone(),
                server_shutdown,
                &ServerOptions::default(),
            )
            .unwrap();
        });
        let stream = TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (mut socket, _) = tungstenite::client(format!("ws://{address}/v1"), stream).unwrap();
        write_json(
            &mut socket,
            &ClientMessage::Hello {
                protocol_version: PROTOCOL_VERSION,
                token: "secret".into(),
                client_id: Uuid::new_v4(),
                resume_from: Vec::new(),
            },
        )
        .unwrap();
        assert!(matches!(
            serde_json::from_str::<ServerMessage>(
                socket.read().unwrap().into_text().unwrap().as_ref()
            )
            .unwrap(),
            ServerMessage::Hello { .. }
        ));
        let request_id = Uuid::new_v4();
        let start = Instant::now();
        write_json(
            &mut socket,
            &ClientMessage::Request(Request {
                request_id,
                session_id: Uuid::nil(),
                runtime_id: Uuid::nil(),
                command: Command::HydrateSession { session_id },
            }),
        )
        .unwrap();
        let mut received = 0;
        let mut response_at = None;
        while received < event_count || response_at.is_none() {
            let message: ServerMessage =
                serde_json::from_str(socket.read().unwrap().into_text().unwrap().as_ref()).unwrap();
            match message {
                ServerMessage::Event(event) => {
                    received += 1;
                    assert_eq!(event.sequence, received as u64, "bulk FIFO order changed");
                }
                ServerMessage::Response {
                    request_id: got, ..
                } => {
                    assert_eq!(got, request_id);
                    response_at = Some((received, start.elapsed()));
                }
                other => panic!("unexpected message: {other:?}"),
            }
        }
        let (before_reply, elapsed) = response_at.unwrap();
        socket.close(None).unwrap();
        shutdown.store(true, Ordering::Release);
        server.join().unwrap();
        eprintln!(
            "navigation with {event_count} queued 8KiB events: {elapsed:?}, {before_reply} events before reply; all {received} delivered in order"
        );
        assert!(
            before_reply < event_count,
            "navigation was queued behind the entire replay"
        );
        assert!(
            elapsed < Duration::from_millis(300),
            "navigation exceeded 300ms under bulk replay"
        );
    }

    #[test]
    fn task_catalog_replies_while_saves_are_blocked() {
        struct BlockedSaveBackend {
            entered: Sender<()>,
            release: Receiver<()>,
        }

        impl Backend for BlockedSaveBackend {
            fn handle(
                &self,
                request: Request,
                _: EventSink,
                _: Option<Uuid>,
            ) -> anyhow::Result<ResponsePayload> {
                if matches!(request.command, Command::SaveTaskState { .. }) {
                    let _ = self.entered.send(());
                    let _ = self.release.recv();
                }
                Ok(ResponsePayload::Ack)
            }
        }

        let (entered, entered_rx) = unbounded();
        let (release, release_rx) = unbounded();
        let dispatcher = RequestDispatcher::new(
            Arc::new(BlockedSaveBackend {
                entered,
                release: release_rx,
            }),
            Arc::new(Hub::default()),
        );
        let (outgoing, responses) = unbounded();
        let dispatch = |command| {
            let request_id = Uuid::new_v4();
            dispatcher.dispatch(
                Request {
                    request_id,
                    session_id: Uuid::nil(),
                    runtime_id: Uuid::nil(),
                    command,
                },
                outgoing.clone(),
                0,
                None,
            );
            request_id
        };
        let mut saves: HashSet<_> = (0..CONTROL_REQUEST_WORKERS + 1)
            .map(|_| {
                dispatch(Command::SaveTaskState {
                    projects: Vec::new(),
                    live_session_ids: Vec::new(),
                    sessions: Vec::new(),
                    session_tails: Vec::new(),
                })
            })
            .collect();
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        session.begin_turn("First prompt");
        let registration = Uuid::new_v4();
        dispatcher.dispatch(
            Request {
                request_id: registration,
                session_id: session.id,
                runtime_id: Uuid::nil(),
                command: Command::SaveTaskState {
                    projects: vec![],
                    live_session_ids: vec![session.id],
                    sessions: vec![session],
                    session_tails: vec![],
                },
            },
            outgoing.clone(),
            0,
            None,
        );
        let catalog = dispatch(Command::LoadTaskState);
        let reply = responses.recv_timeout(Duration::from_secs(2));
        drop(release);
        assert!(matches!(
            reply,
            Ok(ServerMessage::Response { request_id, outcome: ResponseOutcome::Ok { .. } })
                if request_id == catalog
        ));
        // Only the already-running save may precede the registration.
        let ServerMessage::Response { request_id, .. } =
            responses.recv_timeout(Duration::from_secs(2)).unwrap()
        else {
            panic!("missing running save")
        };
        assert!(saves.remove(&request_id));
        assert!(matches!(
            responses.recv_timeout(Duration::from_secs(2)),
            Ok(ServerMessage::Response { request_id, outcome: ResponseOutcome::Ok { .. } })
                if request_id == registration
        ));
        for _ in 0..saves.len() {
            let ServerMessage::Response {
                request_id,
                outcome: ResponseOutcome::Ok { .. },
            } = responses.recv_timeout(Duration::from_secs(2)).unwrap()
            else {
                panic!("expected successful save");
            };
            assert!(saves.remove(&request_id));
        }
        assert!(saves.is_empty());
    }

    #[test]
    fn resource_backlogs_leave_lease_checks_cleanup_and_heavy_requests_responsive() {
        struct BlockedResourceBackend {
            entered: Sender<()>,
            unblock: Receiver<()>,
        }

        impl Backend for BlockedResourceBackend {
            fn handle(
                &self,
                request: Request,
                _: EventSink,
                _: Option<Uuid>,
            ) -> anyhow::Result<ResponsePayload> {
                if matches!(
                    request.command,
                    Command::AgentResources {
                        operation: ResourceOperation::Acquire { .. }
                            | ResourceOperation::Status { .. }
                    }
                ) {
                    let _ = self.entered.send(());
                    let _ = self.unblock.recv();
                }
                Ok(ResponsePayload::Ack)
            }
        }

        let (entered, entered_rx) = unbounded();
        let (unblock, unblock_rx) = unbounded();
        let hub = Arc::new(Hub::default());
        let dispatcher = RequestDispatcher::new(
            Arc::new(BlockedResourceBackend {
                entered,
                unblock: unblock_rx,
            }),
            hub.clone(),
        );
        let (outgoing, responses) = unbounded();
        let mut connection = ConnectionDispatchState::default();
        let task = Uuid::new_v4();
        let id = Uuid::new_v4();
        let dispatch = |connection: &mut ConnectionDispatchState, command| {
            let request_id = Uuid::new_v4();
            assert!(dispatcher.dispatch_from_connection(
                Request {
                    request_id,
                    session_id: task,
                    runtime_id: Uuid::nil(),
                    command,
                },
                RequestReplies::detached(outgoing.clone()),
                0,
                Some(task),
                connection,
                256,
            ));
            request_id
        };
        let poll = || Command::AgentResources {
            operation: ResourceOperation::Status { id: Some(id) },
        };
        dispatch(&mut connection, poll());
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        for _ in 0..=RESOURCE_INVENTORY_QUEUE {
            dispatch(&mut connection, poll());
        }
        assert_eq!(connection.pending.len(), 1);
        let lease = dispatch(
            &mut connection,
            Command::AgentResources {
                operation: ResourceOperation::LeaseStatus { id },
            },
        );
        assert!(matches!(
            responses.recv_timeout(Duration::from_secs(2)).unwrap(),
            ServerMessage::Response { request_id, outcome: ResponseOutcome::Ok { .. } }
                if request_id == lease
        ));

        let acquire = || Command::AgentResources {
            operation: ResourceOperation::Acquire {
                resources: Default::default(),
                purpose: "test".into(),
                holder_pid: std::process::id(),
                wait_seconds: 60,
                parent: None,
            },
        };
        for _ in 0..RESOURCE_REQUEST_WORKERS {
            dispatch(&mut connection, acquire());
        }
        for _ in 0..RESOURCE_REQUEST_WORKERS {
            entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        }
        for _ in 0..=RESOURCE_REQUEST_QUEUE {
            dispatch(&mut connection, acquire());
        }
        assert_eq!(connection.pending.len(), 2);
        assert!(connection.retry_pending(&dispatcher, &hub, true));
        assert_eq!(connection.pending.len(), 2);

        let mut expected = HashSet::from([
            dispatch(
                &mut connection,
                Command::AgentResources {
                    operation: ResourceOperation::Release { id },
                },
            ),
            dispatch(
                &mut connection,
                Command::AgentResources {
                    operation: ResourceOperation::Cancel { id },
                },
            ),
            dispatch(
                &mut connection,
                Command::AgentProjectMap {
                    query: "test".into(),
                    path: None,
                    max_tokens: None,
                    intent: Default::default(),
                    anchors: Vec::new(),
                    known_paths: Vec::new(),
                },
            ),
        ]);
        for _ in 0..expected.len() {
            let ServerMessage::Response {
                request_id,
                outcome: ResponseOutcome::Ok { .. },
            } = responses.recv_timeout(Duration::from_secs(2)).unwrap()
            else {
                panic!("expected successful reply");
            };
            assert!(expected.remove(&request_id));
        }
        drop(unblock);
    }

    /// File browsing and task opening each keep capacity while bulk work waits.
    #[test]
    fn navigation_outruns_saturated_bulk_workers() {
        struct BulkBackend {
            started: Sender<()>,
            release: Receiver<()>,
        }
        impl Backend for BulkBackend {
            fn handle(
                &self,
                request: Request,
                _: EventSink,
                _: Option<Uuid>,
            ) -> anyhow::Result<ResponsePayload> {
                if matches!(
                    request.command,
                    Command::LoadTaskState | Command::ProbeProvider { .. }
                ) || matches!(
                    &request.command,
                    Command::Workspace {
                        operation: WorkspaceOperation::ListTree { root, .. }
                    } if root.as_os_str() == "held-tree"
                ) || matches!(
                    &request.command,
                    Command::Workspace {
                        operation: WorkspaceOperation::LandingJob { id }
                    } if id.is_nil()
                ) {
                    self.started.send(()).unwrap();
                    self.release.recv().unwrap();
                }
                Ok(ResponsePayload::Ack)
            }
        }
        struct Release(Sender<()>);
        impl Drop for Release {
            fn drop(&mut self) {
                for _ in 0..CONTROL_REQUEST_WORKERS
                    + HEAVY_REQUEST_WORKERS
                    + NAVIGATION_REQUEST_WORKERS
                    + 1
                {
                    let _ = self.0.send(());
                }
            }
        }
        let (started, started_rx) = unbounded();
        let (release, release_rx) = unbounded();
        let release = Release(release);
        let dispatcher = RequestDispatcher::new(
            Arc::new(BulkBackend {
                started,
                release: release_rx,
            }),
            Arc::new(Hub::default()),
        );
        let (outgoing, responses) = unbounded();
        let mut bulk_ids = HashSet::new();
        for index in 0..CONTROL_REQUEST_WORKERS + HEAVY_REQUEST_WORKERS {
            let request_id = Uuid::new_v4();
            bulk_ids.insert(request_id);
            let command = if index < CONTROL_REQUEST_WORKERS {
                Command::LoadTaskState
            } else {
                Command::ProbeProvider {
                    provider: ProviderKind::Codex,
                    binary_override: None,
                    discover_models: false,
                    probe_version: false,
                }
            };
            dispatcher.dispatch(
                Request {
                    request_id,
                    session_id: Uuid::nil(),
                    runtime_id: Uuid::nil(),
                    command,
                },
                outgoing.clone(),
                0,
                None,
            );
        }
        for _ in 0..bulk_ids.len() {
            started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        }
        let tree_request = |root: &str| Request {
            request_id: Uuid::new_v4(),
            session_id: Uuid::nil(),
            runtime_id: Uuid::nil(),
            command: Command::Workspace {
                operation: WorkspaceOperation::ListTree {
                    root: PathBuf::from(root),
                    expanded_paths: Vec::new(),
                },
            },
        };
        let tree = tree_request("visible-tree");
        let tree_id = tree.request_id;
        dispatcher.dispatch(tree, outgoing.clone(), 0, None);
        assert!(
            matches!(
                responses.recv_timeout(Duration::from_millis(300)),
                Ok(ServerMessage::Response { request_id, outcome: ResponseOutcome::Ok { .. } })
                    if request_id == tree_id
            ),
            "file tree waited behind unrelated bulk work"
        );

        // A slow tree walk must not take capacity from task opening.
        let held_tree = tree_request("held-tree");
        bulk_ids.insert(held_tree.request_id);
        dispatcher.dispatch(held_tree, outgoing.clone(), 0, None);
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        let commands = [
            Command::Workspace {
                operation: WorkspaceOperation::LandingJob { id: Uuid::new_v4() },
            },
            Command::Workspace {
                operation: WorkspaceOperation::LandingSnapshot {
                    queue_id: Uuid::new_v4(),
                },
            },
            Command::Workspace {
                operation: WorkspaceOperation::CancelQueuedLanding { id: Uuid::new_v4() },
            },
            Command::HydrateSession {
                session_id: Uuid::new_v4(),
            },
            Command::Boss {
                operation: waku_protocol::boss::BossOperation::Open {
                    provider: ProviderKind::Codex,
                    model: None,
                    mode: Default::default(),
                },
            },
            Command::Workspace {
                operation: WorkspaceOperation::ReadTextFile {
                    root: PathBuf::from("."),
                    relative_path: PathBuf::from("report.md"),
                },
            },
            Command::Workspace {
                operation: WorkspaceOperation::ReadBinaryFile {
                    root: PathBuf::from("."),
                    relative_path: PathBuf::from("report.pdf"),
                },
            },
        ];
        for command in commands {
            let label = pool_job_label(&command);
            let request_id = Uuid::new_v4();
            let start = Instant::now();
            dispatcher.dispatch(
                Request {
                    request_id,
                    session_id: Uuid::nil(),
                    runtime_id: Uuid::nil(),
                    command,
                },
                outgoing.clone(),
                0,
                None,
            );
            let response = responses.recv_timeout(Duration::from_millis(300));
            eprintln!(
                "{label} under blocked control and heavy workers: {:?}",
                start.elapsed()
            );
            assert!(
                matches!(response, Ok(ServerMessage::Response { request_id: got, .. })
                if got == request_id),
                "navigation waited behind bulk work"
            );
        }

        // A backlog of landing polls must leave workers available to open a task.
        for _ in 0..NAVIGATION_REQUEST_WORKERS {
            let request_id = Uuid::new_v4();
            bulk_ids.insert(request_id);
            dispatcher.dispatch(
                Request {
                    request_id,
                    session_id: Uuid::nil(),
                    runtime_id: Uuid::nil(),
                    command: Command::Workspace {
                        operation: WorkspaceOperation::LandingJob { id: Uuid::nil() },
                    },
                },
                outgoing.clone(),
                0,
                None,
            );
        }
        for _ in 0..NAVIGATION_REQUEST_WORKERS {
            started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        }
        let request_id = Uuid::new_v4();
        dispatcher.dispatch(
            Request {
                request_id,
                session_id: Uuid::nil(),
                runtime_id: Uuid::nil(),
                command: Command::HydrateSession {
                    session_id: Uuid::new_v4(),
                },
            },
            outgoing,
            0,
            None,
        );
        assert!(
            matches!(
                responses.recv_timeout(Duration::from_secs(2)),
                Ok(ServerMessage::Response { request_id: got, .. }) if got == request_id
            ),
            "task hydration waited behind landing status polls"
        );
        drop(release);
        // Every admitted bulk request still completes after its own work unblocks.
        while !bulk_ids.is_empty() {
            let ServerMessage::Response {
                request_id,
                outcome,
            } = responses.recv_timeout(Duration::from_secs(2)).unwrap()
            else {
                panic!("expected a bulk reply")
            };
            assert!(bulk_ids.remove(&request_id));
            assert!(matches!(outcome, ResponseOutcome::Ok { .. }));
        }
    }

    struct BlockingProbeBackend {
        probe_started: Sender<()>,
        release_probe: Receiver<()>,
    }

    impl Backend for BlockingProbeBackend {
        fn handle(
            &self,
            request: Request,
            _: EventSink,
            _agent: Option<Uuid>,
        ) -> anyhow::Result<ResponsePayload> {
            if matches!(request.command, Command::ProbeProvider { .. }) {
                self.probe_started.send(()).unwrap();
                self.release_probe.recv().unwrap();
            }
            Ok(ResponsePayload::Ack)
        }
    }

    #[test]
    fn slow_background_command_does_not_block_session_hydration() {
        let (outgoing, response_rx) = unbounded();
        let (probe_started, probe_started_rx) = bounded(1);
        let (release_probe, release_probe_rx) = bounded(1);
        let backend: Arc<dyn Backend> = Arc::new(BlockingProbeBackend {
            probe_started,
            release_probe: release_probe_rx,
        });
        let hub = Arc::new(Hub::default());
        let dispatcher = RequestDispatcher::new(backend, hub);

        let probe_id = Uuid::new_v4();
        dispatcher.dispatch(
            Request {
                request_id: probe_id,
                session_id: Uuid::nil(),
                runtime_id: Uuid::nil(),
                command: Command::ProbeProvider {
                    provider: waku_protocol::model::ProviderKind::Codex,
                    binary_override: None,
                    discover_models: false,
                    probe_version: false,
                },
            },
            outgoing.clone(),
            0,
            None,
        );
        probe_started_rx
            .recv_timeout(Duration::from_secs(1))
            .unwrap();

        let hydration_id = Uuid::new_v4();
        dispatcher.dispatch(
            Request {
                request_id: hydration_id,
                session_id: Uuid::nil(),
                runtime_id: Uuid::nil(),
                command: Command::HydrateSession {
                    session_id: Uuid::new_v4(),
                },
            },
            outgoing,
            0,
            None,
        );
        assert!(matches!(
            response_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            ServerMessage::Response { request_id, .. } if request_id == hydration_id
        ));

        release_probe.send(()).unwrap();
        assert!(matches!(
            response_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            ServerMessage::Response { request_id, .. } if request_id == probe_id
        ));
    }

    struct ComputerUseQueueBackend {
        handled: Sender<(Uuid, String)>,
        release: Receiver<()>,
    }
    impl Backend for ComputerUseQueueBackend {
        fn handle(
            &self,
            request: Request,
            _: EventSink,
            _: Option<Uuid>,
        ) -> anyhow::Result<ResponsePayload> {
            let action = match request.command {
                Command::AgentComputerUse { code, .. } => code,
                Command::AgentComputerUseRun { .. } => "run".into(),
                Command::CancelComputerUse => "cancel".into(),
                _ => "other".into(),
            };
            self.handled
                .send((request.session_id, action.clone()))
                .unwrap();
            if action == "wait" {
                self.release.recv().unwrap();
            }
            Ok(ResponsePayload::Ack)
        }
    }

    #[test]
    fn computer_use_queue_serializes_calls_without_blocking_control_or_other_tasks() {
        let task = Uuid::new_v4();
        let other = Uuid::new_v4();
        let (handled, received) = unbounded();
        let (release, release_rx) = bounded(1);
        struct Release(Sender<()>);
        impl Drop for Release {
            fn drop(&mut self) {
                let _ = self.0.try_send(());
            }
        }
        let release = Release(release);
        let dispatcher = RequestDispatcher::new(
            Arc::new(ComputerUseQueueBackend {
                handled,
                release: release_rx,
            }),
            Arc::new(Hub::default()),
        );
        let (outgoing, _responses) = unbounded();
        let call = |task, code: &str, outgoing: Sender<ServerMessage>| {
            dispatcher.dispatch(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id: task,
                    runtime_id: Uuid::nil(),
                    command: Command::AgentComputerUse {
                        code: code.into(),
                        timeout_ms: None,
                        title: None,
                    },
                },
                outgoing,
                0,
                Some(task),
            )
        };
        let run = |task, outgoing: Sender<ServerMessage>| {
            dispatcher.dispatch(
                Request {
                    request_id: Uuid::new_v4(),
                    session_id: task,
                    runtime_id: Uuid::nil(),
                    command: Command::AgentComputerUseRun {
                        request: waku_protocol::computer_use::ComputerUseRunRequest {
                            url: "https://example.test".into(),
                            goal: "Check the page".into(),
                            values: Default::default(),
                            verify: None,
                            max_actions: None,
                            timeout_ms: None,
                        },
                    },
                },
                outgoing,
                0,
                Some(task),
            )
        };
        call(task, "wait", outgoing.clone());
        assert_eq!(
            received.recv_timeout(Duration::from_secs(2)).unwrap(),
            (task, "wait".into())
        );
        for index in 0..7 {
            call(task, &format!("queued-{index}"), outgoing.clone());
        }
        run(task, outgoing.clone());
        let (overflow, response) = unbounded();
        call(task, "must-not-run", overflow);
        let ServerMessage::Response {
            outcome: ResponseOutcome::Error { error },
            ..
        } = response.recv_timeout(Duration::from_secs(2)).unwrap()
        else {
            panic!("queue must refuse excess work");
        };
        assert!(error.message.contains("queue is full"));
        assert!(received.try_recv().is_err());
        call(other, "independent", outgoing.clone());
        assert_eq!(
            received.recv_timeout(Duration::from_secs(2)).unwrap(),
            (other, "independent".into())
        );
        dispatcher.dispatch(
            Request {
                request_id: Uuid::new_v4(),
                session_id: task,
                runtime_id: Uuid::nil(),
                command: Command::CancelComputerUse,
            },
            outgoing,
            0,
            None,
        );
        assert_eq!(
            received.recv_timeout(Duration::from_secs(2)).unwrap(),
            (task, "cancel".into())
        );
        release.0.send(()).unwrap();
        for index in 0..7 {
            assert_eq!(
                received.recv_timeout(Duration::from_secs(2)).unwrap(),
                (task, format!("queued-{index}"))
            );
        }
        assert_eq!(
            received.recv_timeout(Duration::from_secs(2)).unwrap(),
            (task, "run".into())
        );
    }

    struct RuntimeOrderingBackend {
        blocked_session_id: Uuid,
        handled: Sender<(Uuid, &'static str)>,
        release_start: Receiver<()>,
    }

    impl Backend for RuntimeOrderingBackend {
        fn handle(
            &self,
            request: Request,
            _: EventSink,
            _agent: Option<Uuid>,
        ) -> anyhow::Result<ResponsePayload> {
            let command = match request.command {
                Command::Start { .. } => {
                    self.handled.send((request.session_id, "start")).unwrap();
                    if request.session_id == self.blocked_session_id {
                        self.release_start.recv().unwrap();
                    }
                    return Ok(ResponsePayload::Started {
                        supports_steer: true,
                        supports_user_input_actions: false,
                    });
                }
                Command::Prompt { .. } => "prompt",
                Command::CloseSession => "close",
                _ => "other",
            };
            self.handled.send((request.session_id, command)).unwrap();
            Ok(ResponsePayload::Ack)
        }
    }

    #[test]
    fn runtime_commands_are_ordered_per_session_without_blocking_other_sessions() {
        let blocked_session_id = Uuid::new_v4();
        let blocked_runtime_id = Uuid::new_v4();
        let other_session_id = Uuid::new_v4();
        let other_runtime_id = Uuid::new_v4();
        let (handled, handled_rx) = unbounded();
        let (release_start, release_start_rx) = bounded(1);
        let dispatcher = RequestDispatcher::new(
            Arc::new(RuntimeOrderingBackend {
                blocked_session_id,
                handled,
                release_start: release_start_rx,
            }),
            Arc::new(Hub::default()),
        );
        let (start_outgoing, start_responses) = unbounded();
        let (second_client_outgoing, second_client_responses) = unbounded();
        let (other_outgoing, other_responses) = unbounded();

        let blocked_start_id = Uuid::new_v4();
        dispatcher.dispatch(
            Request {
                request_id: blocked_start_id,
                session_id: blocked_session_id,
                runtime_id: blocked_runtime_id,
                command: Command::Start {
                    options: test_start_options(),
                },
            },
            start_outgoing,
            0,
            None,
        );
        assert_eq!(
            handled_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            (blocked_session_id, "start")
        );

        let prompt_id = Uuid::new_v4();
        dispatcher.dispatch(
            Request {
                request_id: prompt_id,
                session_id: blocked_session_id,
                runtime_id: blocked_runtime_id,
                command: Command::Prompt {
                    runtime_mode: None,
                    prompt: "after start".into(),
                    turn_id: None,
                    message_id: None,
                    hidden: false,
                    attachments: Vec::new(),
                },
            },
            second_client_outgoing,
            0,
            None,
        );

        let other_start_id = Uuid::new_v4();
        dispatcher.dispatch(
            Request {
                request_id: other_start_id,
                session_id: other_session_id,
                runtime_id: other_runtime_id,
                command: Command::Start {
                    options: test_start_options(),
                },
            },
            other_outgoing.clone(),
            0,
            None,
        );
        assert_eq!(
            handled_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            (other_session_id, "start")
        );
        assert!(matches!(
            other_responses
                .recv_timeout(Duration::from_secs(1))
                .unwrap(),
            ServerMessage::Response { request_id, .. } if request_id == other_start_id
        ));
        assert!(handled_rx.recv_timeout(Duration::from_millis(50)).is_err());

        release_start.send(()).unwrap();
        assert!(matches!(
            start_responses
                .recv_timeout(Duration::from_secs(1))
                .unwrap(),
            ServerMessage::Response { request_id, .. } if request_id == blocked_start_id
        ));
        assert_eq!(
            handled_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            (blocked_session_id, "prompt")
        );
        assert!(matches!(
            second_client_responses
                .recv_timeout(Duration::from_secs(1))
                .unwrap(),
            ServerMessage::Response { request_id, .. } if request_id == prompt_id
        ));

        let blocked_close_id = Uuid::new_v4();
        dispatcher.dispatch(
            Request {
                request_id: blocked_close_id,
                session_id: blocked_session_id,
                runtime_id: blocked_runtime_id,
                command: Command::CloseSession,
            },
            other_outgoing.clone(),
            0,
            None,
        );
        let other_close_id = Uuid::new_v4();
        dispatcher.dispatch(
            Request {
                request_id: other_close_id,
                session_id: other_session_id,
                runtime_id: other_runtime_id,
                command: Command::CloseSession,
            },
            other_outgoing,
            0,
            None,
        );
        let mut close_responses = [false; 2];
        for _ in 0..2 {
            let ServerMessage::Response { request_id, .. } = other_responses
                .recv_timeout(Duration::from_secs(1))
                .unwrap()
            else {
                panic!("expected a close response");
            };
            if request_id == blocked_close_id {
                close_responses[0] = true;
            } else if request_id == other_close_id {
                close_responses[1] = true;
            }
        }
        assert_eq!(close_responses, [true, true]);
    }

    fn test_start_options() -> WireDriverStartOptions {
        WireDriverStartOptions {
            provider: "codex".into(),
            binary: PathBuf::from("codex"),
            cwd: PathBuf::from("."),
            mode: "fullAccess".into(),
            model: None,
            reasoning_effort: None,
            service_tier: None,
            context_window: None,
            agent_preset: None,
            computer_use_enabled: false,
            read_own_transcript: false,
            provider_cursor: None,
        }
    }

    #[derive(Default)]
    struct WebhookBackend {
        calls: Mutex<Vec<(Uuid, String)>>,
    }

    impl Backend for WebhookBackend {
        fn handle(
            &self,
            _request: Request,
            _events: EventSink,
            _agent: Option<Uuid>,
        ) -> anyhow::Result<ResponsePayload> {
            Ok(ResponsePayload::Ack)
        }

        fn trigger_automation_webhook(
            &self,
            automation_id: Uuid,
            key: &str,
        ) -> anyhow::Result<Option<waku_protocol::automations::AutomationRun>> {
            self.calls.lock().push((automation_id, key.to_owned()));
            if key != "secret-key" {
                return Ok(None);
            }
            let now = waku_protocol::model::unix_time();
            Ok(Some(waku_protocol::automations::AutomationRun {
                id: Uuid::new_v4(),
                automation_id,
                trigger: waku_protocol::automations::AutomationTrigger::Webhook,
                status: waku_protocol::automations::AutomationRunStatus::Pending,
                scheduled_for: now,
                started_at: None,
                finished_at: None,
                session_id: None,
                message_id: None,
                turn_id: None,
                error: None,
                precheck: None,
                refusal_key: None,
                refusal_count: 0,
                created_at: now,
                updated_at: now,
            }))
        }
    }

    #[test]
    fn automation_webhook_answers_plain_http_posts() {
        use std::io::Read as _;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = shutdown.clone();
        let backend = Arc::new(WebhookBackend::default());
        let server_backend = backend.clone();
        let server = std::thread::spawn(move || {
            serve(
                listener,
                "secret".into(),
                server_backend,
                server_shutdown,
                ServerOptions::default(),
            )
            .unwrap()
        });

        let automation_id = Uuid::new_v4();
        let post = |target: &str| -> String {
            let mut stream = TcpStream::connect(address).unwrap();
            write!(
                stream,
                "POST {target} HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n"
            )
            .unwrap();
            stream.flush().unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            response
        };

        let response = post(&format!(
            "/automations/{automation_id}/trigger?key=secret-key"
        ));
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert_eq!(
            backend.calls.lock().as_slice(),
            &[(automation_id, "secret-key".to_owned())]
        );

        let response = post(&format!("/automations/{automation_id}/trigger?key=wrong"));
        assert!(response.starts_with("HTTP/1.1 404"), "{response}");
        let response = post("/automations/not-a-uuid/trigger?key=secret-key");
        assert!(response.starts_with("HTTP/1.1 404"), "{response}");

        // A non-POST request on the route is a 405; anything else — like the
        // WebSocket client below — still falls through to the handshake.
        let mut stream = TcpStream::connect(address).unwrap();
        write!(
            stream,
            "GET /automations/{automation_id}/trigger?key=secret-key HTTP/1.1\r\nHost: localhost\r\n\r\n"
        )
        .unwrap();
        stream.flush().unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 405"), "{response}");

        DaemonClient::connect(&address.to_string(), "secret".into()).unwrap();
        shutdown.store(true, Ordering::Release);
        server.join().unwrap();
    }

    #[test]
    fn remote_exposure_rotates_credentials_on_the_same_port_and_survives_failed_rebinds() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = shutdown.clone();
        let server = std::thread::spawn(move || {
            serve(
                listener,
                "secret".into(),
                Arc::new(TestBackend::default()),
                server_shutdown,
                ServerOptions::default(),
            )
            .unwrap()
        });
        let client = DaemonClient::connect(&address.to_string(), "secret".into()).unwrap();
        let expose = |port, token: &str, origin: &str| {
            client.request(
                Uuid::nil(),
                Uuid::nil(),
                Command::SetDaemonExposure {
                    exposure: Some(DaemonExposure {
                        port,
                        token: token.into(),
                        allowed_origins: vec![origin.into()],
                    }),
                },
            )
        };
        // Let the OS select a free port, then keep that port for subsequent
        // settings changes, just as the Daemon settings screen does.
        let port = match expose(0, "old-token", "https://old.example").unwrap() {
            ResponsePayload::Exposure { port: Some(port) } => port,
            other => panic!("unexpected exposure response: {other:?}"),
        };
        let remote_address = format!("127.0.0.1:{port}");
        let remote = DaemonClient::connect(&remote_address, "old-token".into()).unwrap();
        let result = expose(port, "new-token", "https://new.example");
        if result.is_err() {
            shutdown.store(true, Ordering::Release);
            server.join().unwrap();
            panic!("rotating credentials on the existing port failed: {result:?}");
        }
        assert!(
            matches!(result.unwrap(), ResponsePayload::Exposure { port: Some(same) } if same == port)
        );
        assert!(DaemonClient::connect(&remote_address, "old-token".into()).is_err());
        let replacement = DaemonClient::connect(&remote_address, "new-token".into()).unwrap();
        // Changing the origin allowlist must take effect on the same port.
        use tungstenite::client::IntoClientRequest as _;
        for (origin, allowed) in [
            ("https://old.example", false),
            ("https://new.example", true),
        ] {
            let mut request = format!("ws://{remote_address}/v1")
                .into_client_request()
                .unwrap();
            request
                .headers_mut()
                .insert(ORIGIN, origin.parse().unwrap());
            let stream = TcpStream::connect(&remote_address).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            match tungstenite::client(request, stream) {
                Ok((mut socket, _)) => {
                    assert!(allowed, "revoked origin was accepted");
                    let _ = socket.close(None);
                }
                Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(response))) => {
                    assert!(!allowed, "new origin was rejected");
                    assert_eq!(response.status(), StatusCode::FORBIDDEN);
                }
                Err(error) => panic!("unexpected handshake failure: {error}"),
            }
        }

        let occupied = TcpListener::bind("0.0.0.0:0").unwrap();
        assert!(
            expose(
                occupied.local_addr().unwrap().port(),
                "third-token",
                "https://third.example"
            )
            .is_err()
        );
        // Failed replacement must preserve both the live connection and its
        // credentials; it must not partially apply the requested config.
        replacement
            .request(Uuid::nil(), Uuid::nil(), Command::GetSettings)
            .unwrap();
        assert!(DaemonClient::connect(&remote_address, "new-token".into()).is_ok());
        assert!(DaemonClient::connect(&remote_address, "third-token".into()).is_err());
        let deadline = Instant::now() + Duration::from_secs(2);
        while !remote.is_disconnected() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            remote.is_disconnected(),
            "old authenticated connection survived token rotation"
        );
        shutdown.store(true, Ordering::Release);
        server.join().unwrap();
    }

    #[test]
    fn runtime_exposure_opens_and_closes_a_second_listener() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = shutdown.clone();
        let server = std::thread::spawn(move || {
            serve(
                listener,
                "secret".into(),
                Arc::new(TestBackend::default()),
                server_shutdown,
                ServerOptions {
                    allow_shutdown: true,
                    ..ServerOptions::default()
                },
            )
            .unwrap()
        });
        let client = DaemonClient::connect(&address.to_string(), "secret".into()).unwrap();
        let expose = |exposure: Option<DaemonExposure>| {
            client
                .request(
                    Uuid::nil(),
                    Uuid::nil(),
                    Command::SetDaemonExposure { exposure },
                )
                .unwrap()
        };

        let port = match expose(Some(DaemonExposure {
            port: 0,
            allowed_origins: Vec::new(),
            token: "remote".into(),
        })) {
            ResponsePayload::Exposure { port: Some(port) } => port,
            other => panic!("unexpected exposure response: {other:?}"),
        };

        // The exposed listener authenticates with its own token…
        let remote = DaemonClient::connect(&format!("127.0.0.1:{port}"), "remote".into()).unwrap();
        assert!(matches!(
            remote
                .request(Uuid::nil(), Uuid::nil(), Command::GetSettings)
                .unwrap(),
            ResponsePayload::Settings { .. }
        ));
        // …and rejects the loopback token.
        assert!(DaemonClient::connect(&format!("127.0.0.1:{port}"), "secret".into()).is_err());

        // Reapplying the same config is a no-op — the listener survives.
        assert!(matches!(
            expose(Some(DaemonExposure {
                port: 0,
                allowed_origins: Vec::new(),
                token: "remote".into(),
            })),
            ResponsePayload::Exposure {
                port: Some(same)
            } if same == port
        ));
        remote
            .request(Uuid::nil(), Uuid::nil(), Command::GetSettings)
            .unwrap();

        // Unexposing closes the listener; the loopback side never noticed.
        assert!(matches!(
            expose(None),
            ResponsePayload::Exposure { port: None }
        ));
        assert!(DaemonClient::connect(&format!("127.0.0.1:{port}"), "remote".into()).is_err());
        client
            .request(Uuid::nil(), Uuid::nil(), Command::GetSettings)
            .unwrap();

        drop(remote);
        client.shutdown();
        server.join().unwrap();
    }
}

#[cfg(test)]
#[path = "request_queue_tests.rs"]
mod request_queue_tests;

#[cfg(test)]
#[path = "queue_admission_tests.rs"]
mod queue_admission_tests;

#[cfg(test)]
#[path = "runtime_cancel_tests.rs"]
mod runtime_cancel_tests;
