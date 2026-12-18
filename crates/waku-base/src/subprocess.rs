//! A process-wide bound on concurrent bounded-duration subprocesses.
//!
//! Request pools cap how many *requests* run at once, but what actually
//! hurts a loaded machine is how many children are alive at once — a dozen
//! `git` invocations or provider probes each fork and fight over the disk.
//! `command_env` routes every bounded-duration spawn (`Proc::output`,
//! `Proc::status`, `Proc::spawn_bounded`) through [`acquire`]. Children
//! beyond the permit budget wait inside the spawn call itself.
//! Other processes share eight slots. The daemon has seven shared slots
//! plus one each for checkout status and prompt-start captures.
//!
//! Long-lived children — provider sessions, services, terminals — must not
//! hold a permit: they would park it for hours and starve everything else.
//! Those spawns use `Proc::spawn`, which never gates.
//!
//! Per-label counters feed `daemon-stats.jsonl` so a saturated gate is
//! diagnosable after the fact: `wait_ms` shows the cap itself hurting,
//! `hold_ms`/`max_hold_ms` show which label hogs permits.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use waku_protocol::SubprocessLabelSample;

const DEFAULT_SUBPROCESS_SLOTS: usize = 8;
const DAEMON_SHARED_SUBPROCESS_SLOTS: usize = 7;
/// A spawn that cannot get a permit this long fails without starting a child.
const PERMIT_WAIT: Duration = Duration::from_secs(60);
/// One child holding a permit this long earns a stderr line; the aggregate
/// counters record that it happened but not *when*.
const OUTLIER_HOLD: Duration = Duration::from_secs(60);

type PermitTokens = (
    crossbeam_channel::Sender<()>,
    crossbeam_channel::Receiver<()>,
);

struct PermitPool {
    shared: PermitTokens,
    checkout_status: Option<PermitTokens>,
    prompt_start: Option<PermitTokens>,
}

fn tokens(count: usize) -> PermitTokens {
    let (sender, receiver) = crossbeam_channel::bounded(count);
    for _ in 0..count {
        sender.try_send(()).expect("a fresh channel has room");
    }
    (sender, receiver)
}

static PERMITS: OnceLock<PermitPool> = OnceLock::new();

/// Keep one slot each for checkout status and prompt-start captures.
/// Call once at daemon startup before acquiring any permits.
pub fn reserve_interactive_slots() {
    assert!(
        PERMITS
            .set(PermitPool {
                shared: tokens(DAEMON_SHARED_SUBPROCESS_SLOTS),
                checkout_status: Some(tokens(1)),
                prompt_start: Some(tokens(1)),
            })
            .is_ok(),
        "subprocess permits must be configured before first use"
    );
}

#[derive(Clone, Copy)]
pub enum InteractiveOperation {
    CheckoutStatus,
    PromptStart,
}

thread_local! {
    static INTERACTIVE: Cell<Option<InteractiveOperation>> = const { Cell::new(None) };
}

/// Give bounded subprocesses started on this thread access to the reserved
/// slot for the duration of a synchronous interactive operation.
pub fn with_interactive_permits<T>(
    class: InteractiveOperation,
    operation: impl FnOnce() -> T,
) -> T {
    struct Restore<'a>(
        &'a Cell<Option<InteractiveOperation>>,
        Option<InteractiveOperation>,
    );

    impl Drop for Restore<'_> {
        fn drop(&mut self) {
            self.0.set(self.1);
        }
    }

    INTERACTIVE.with(|active| {
        let _restore = Restore(active, active.replace(Some(class)));
        operation()
    })
}

fn permits() -> &'static PermitPool {
    PERMITS.get_or_init(|| PermitPool {
        shared: tokens(DEFAULT_SUBPROCESS_SLOTS),
        checkout_status: None,
        prompt_start: None,
    })
}

fn receive_permit<'a>(
    shared: &'a PermitTokens,
    interactive: Option<&'a PermitTokens>,
    wait: Duration,
) -> Result<&'a crossbeam_channel::Sender<()>, crossbeam_channel::RecvTimeoutError> {
    use crossbeam_channel::{RecvTimeoutError, Select};

    let Some(interactive) = interactive else {
        shared.1.recv_timeout(wait)?;
        return Ok(&shared.0);
    };
    // Prefer the reserved slot so shared slots stay available for other work.
    let mut select = Select::new_biased();
    let reserved = select.recv(&interactive.1);
    select.recv(&shared.1);
    let ready = select
        .select_timeout(wait)
        .map_err(|_| RecvTimeoutError::Timeout)?;
    let (sender, receiver) = if ready.index() == reserved {
        interactive
    } else {
        shared
    };
    ready
        .recv(receiver)
        .map_err(|_| RecvTimeoutError::Disconnected)?;
    Ok(sender)
}

#[derive(Default)]
struct LabelStats {
    waiting: u32,
    slow_waits: u64,
    slow_holds: u64,
    spawns: u64,
    in_flight: u32,
    hold_ms: u64,
    max_hold_ms: u64,
    wait_ms: u64,
    max_wait_ms: u64,
}

fn stats() -> &'static Mutex<HashMap<String, LabelStats>> {
    static STATS: OnceLock<Mutex<HashMap<String, LabelStats>>> = OnceLock::new();
    STATS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Aggregate only, without executable names or argument-derived labels.
/// Wait and hold counters are cumulative so two samplers cannot consume
/// each other's evidence. In-flight includes callers still waiting.
#[derive(Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    pub in_flight: u64,
    pub git_in_flight: u64,
    pub waiting: u64,
    pub wait_ms: u64,
    pub hold_ms: u64,
    pub slow_waits: u64,
    pub slow_holds: u64,
}

pub fn activity() -> Activity {
    let mut result = Activity::default();
    for (label, entry) in stats().lock().expect("subprocess stats lock").iter() {
        result.in_flight += u64::from(entry.in_flight);
        if label == "git" || label.starts_with("git:") {
            result.git_in_flight += u64::from(entry.in_flight);
        }
        result.waiting += u64::from(entry.waiting);
        result.wait_ms += entry.wait_ms;
        result.hold_ms += entry.hold_ms;
        result.slow_holds += entry.slow_holds;
        result.slow_waits += entry.slow_waits;
    }
    result
}

/// The wire snapshot `crate::stats` folds into each `daemon-stats.jsonl`
/// sample. Counters accumulate over the daemon's lifetime; `in_flight`
/// reads live.
pub fn snapshot() -> BTreeMap<String, SubprocessLabelSample> {
    stats()
        .lock()
        .expect("subprocess stats lock")
        .iter()
        .map(|(label, stats)| {
            (
                label.clone(),
                SubprocessLabelSample {
                    spawns: stats.spawns,
                    in_flight: stats.in_flight,
                    hold_ms: stats.hold_ms,
                    max_hold_ms: stats.max_hold_ms,
                    wait_ms: stats.wait_ms,
                    max_wait_ms: stats.max_wait_ms,
                },
            )
        })
        .collect()
}

/// A held spawn slot. Dropping returns the token and
/// records the hold; carrying it inside a child handle extends the hold to
/// the handle's lifetime.
pub struct Permit {
    tokens: crossbeam_channel::Sender<()>,
    label: String,
    started: Instant,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let held_ms = self.started.elapsed().as_millis() as u64;
        {
            let mut stats = stats().lock().expect("subprocess stats lock");
            let entry = stats.entry(self.label.clone()).or_default();
            entry.in_flight = entry.in_flight.saturating_sub(1);
            entry.spawns += 1;
            entry.hold_ms += held_ms;
            entry.slow_holds += u64::from(held_ms >= 5_000);
            entry.max_hold_ms = entry.max_hold_ms.max(held_ms);
        }
        // Try-send rather than send: a full channel would mean a bug
        // minted extra tokens, and blocking inside a drop must never happen.
        let _ = self.tokens.try_send(());
        if held_ms >= OUTLIER_HOLD.as_millis() as u64 {
            eprintln!(
                "goddard-daemon: subprocess `{}` held a spawn slot for {held_ms}ms",
                self.label
            );
        }
    }
}

fn acquire_on(pool: &PermitPool, label: String, deadline: Instant) -> io::Result<Permit> {
    acquire_cancellable_on(pool, label, deadline, None)
}

fn acquire_cancellable_on(
    pool: &PermitPool,
    label: String,
    deadline: Instant,
    cancellation: Option<&AtomicBool>,
) -> io::Result<Permit> {
    {
        let mut stats = stats().lock().expect("subprocess stats lock");
        let entry = stats.entry(label.clone()).or_default();
        entry.in_flight += 1;
        entry.waiting += 1;
    }
    let waited = Instant::now();
    let interactive = match INTERACTIVE.get() {
        Some(InteractiveOperation::CheckoutStatus) => pool.checkout_status.as_ref(),
        Some(InteractiveOperation::PromptStart) => pool.prompt_start.as_ref(),
        None => None,
    };
    let slot = loop {
        if cancellation.is_some_and(|cancelled| cancelled.load(Ordering::Acquire)) {
            break None;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break None;
        }
        let wait = if cancellation.is_some() {
            remaining.min(Duration::from_millis(10))
        } else {
            remaining
        };
        match receive_permit(&pool.shared, interactive, wait) {
            Ok(sender) => break Some(sender),
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break None,
        }
    };
    let cancelled = cancellation.is_some_and(|cancelled| cancelled.load(Ordering::Acquire));
    let expired = Instant::now() >= deadline;
    let wait_ms = waited.elapsed().as_millis() as u64;
    {
        let mut stats = stats().lock().expect("subprocess stats lock");
        let entry = stats.entry(label.clone()).or_default();
        entry.waiting -= 1;
        entry.slow_waits += u64::from(wait_ms >= 1_000);
        entry.wait_ms += wait_ms;
        entry.max_wait_ms = entry.max_wait_ms.max(wait_ms);
        if slot.is_none() || expired || cancelled {
            entry.in_flight = entry.in_flight.saturating_sub(1);
        }
    }
    match slot {
        Some(sender) if !expired && !cancelled => Ok(Permit {
            tokens: sender.clone(),
            label,
            started: Instant::now(),
        }),
        slot => {
            if let Some(sender) = slot {
                let _ = sender.try_send(());
            }
            Err(if cancelled {
                io::Error::new(
                    io::ErrorKind::Interrupted,
                    format!("subprocess `{label}` cancelled waiting for a spawn slot"),
                )
            } else {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("subprocess `{label}` deadline expired waiting for a spawn slot"),
                )
            })
        }
    }
}

/// Wait for a spawn slot for `label`, failing after [`PERMIT_WAIT`].
pub fn acquire(label: String) -> io::Result<Permit> {
    acquire_until(label, Instant::now() + PERMIT_WAIT)
}

/// Acquire before the request's absolute deadline. Queueing consumes that
/// same deadline; a timed-out request never starts a child without a permit.
pub fn acquire_until(label: String, deadline: Instant) -> io::Result<Permit> {
    acquire_on(permits(), label, deadline)
}

pub fn acquire_cancellable_until(
    label: String,
    deadline: Instant,
    cancellation: &AtomicBool,
) -> io::Result<Permit> {
    acquire_cancellable_on(permits(), label, deadline, Some(cancellation))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn test_pool(count: usize) -> PermitPool {
        PermitPool {
            shared: tokens(count),
            checkout_status: None,
            prompt_start: None,
        }
    }

    #[test]
    fn interactive_operations_use_separate_reservations_and_can_borrow_shared_capacity() {
        use InteractiveOperation::{CheckoutStatus, PromptStart};

        let pool = PermitPool {
            shared: tokens(1),
            checkout_status: Some(tokens(1)),
            prompt_start: Some(tokens(1)),
        };
        let acquire =
            |label: &str, timeout| acquire_on(&pool, label.into(), Instant::now() + timeout);
        let ready = Duration::from_secs(5);
        let saturated = Duration::from_millis(30);
        let prompt =
            with_interactive_permits(PromptStart, || acquire("reserve-prompt", ready)).unwrap();
        // Acquiring interactive capacity first leaves the shared slot free.
        let ordinary = acquire("reserve-ordinary", ready).unwrap();
        let checkout =
            with_interactive_permits(CheckoutStatus, || acquire("reserve-checkout", ready))
                .unwrap();
        drop(checkout);
        assert_eq!(
            with_interactive_permits(PromptStart, || acquire("reserve-saturated", saturated))
                .err()
                .expect("prompt start cannot take the free checkout reservation")
                .kind(),
            io::ErrorKind::TimedOut,
        );
        drop(ordinary);
        let shared =
            with_interactive_permits(PromptStart, || acquire("reserve-spillover", ready)).unwrap();
        drop(prompt);
        assert_eq!(
            acquire("reserve-inaccessible", saturated)
                .err()
                .expect("ordinary work cannot use a free reserved slot")
                .kind(),
            io::ErrorKind::TimedOut,
        );
        drop(shared);
        assert!(acquire("reserve-recovered", ready).is_ok());
    }

    #[test]
    fn a_permit_waits_until_a_token_frees() {
        let tokens = test_pool(1);
        let first = acquire_on(
            &tokens,
            "test-first".to_owned(),
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap();
        let (done_tx, done_rx) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let permit = acquire_on(
                &tokens,
                "test-late".to_owned(),
                Instant::now() + Duration::from_secs(5),
            )
            .unwrap();
            let _ = done_tx.send(());
            drop(permit);
        });
        assert!(
            done_rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "a second acquire should still be waiting"
        );
        drop(first);
        done_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("a freed token should unblock the waiter");
        thread.join().unwrap();
    }

    #[test]
    fn a_timed_out_waiter_does_not_receive_or_mint_a_permit() {
        let tokens = test_pool(1);
        let first = acquire_on(
            &tokens,
            "test-holder".to_owned(),
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap();
        let label = "test-expired-waiter".to_owned();
        let error = acquire_on(
            &tokens,
            label.clone(),
            Instant::now() + Duration::from_millis(20),
        )
        .err()
        .expect("saturated admission must fail");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(snapshot()[&label].in_flight, 0);
        assert_eq!(snapshot()[&label].spawns, 0);
        assert!(tokens.shared.1.try_recv().is_err());
        drop(first);
        assert!(tokens.shared.1.try_recv().is_ok());
        assert!(tokens.shared.1.try_recv().is_err());
    }

    #[test]
    fn cancellation_releases_a_saturated_waiter_without_minting_a_token() {
        let tokens = test_pool(1);
        let held = acquire_on(
            &tokens,
            "cancel-test-holder".into(),
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap();
        let cancellation = AtomicBool::new(false);
        let label = "cancel-test-waiter";
        std::thread::scope(|scope| {
            let waiter = scope.spawn(|| {
                acquire_cancellable_on(
                    &tokens,
                    label.into(),
                    Instant::now() + Duration::from_secs(5),
                    Some(&cancellation),
                )
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            // Observe admission while the sole slot is held, rather than
            // assuming a sleep proves that this waiter has entered the queue.
            while snapshot()
                .get(label)
                .is_none_or(|value| value.in_flight == 0)
            {
                assert!(Instant::now() < deadline, "waiter did not enter admission");
                std::thread::sleep(Duration::from_millis(1));
            }
            // Record one whole wait, rather than the internal polling slices.
            std::thread::sleep(Duration::from_millis(35));
            let signalled = Instant::now();
            cancellation.store(true, Ordering::Release);
            let error = waiter
                .join()
                .unwrap()
                .err()
                .expect("cancelled admission must fail");
            assert_eq!(error.kind(), io::ErrorKind::Interrupted);
            assert!(signalled.elapsed() < Duration::from_millis(250));
        });
        let sample = &snapshot()[label];
        assert_eq!(sample.in_flight, 0);
        assert_eq!(sample.spawns, 0);
        assert!(sample.max_wait_ms >= 30);
        assert!(tokens.shared.1.try_recv().is_err());
        drop(held);
        let fresh = acquire_on(
            &tokens,
            "cancel-test-recovered".into(),
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap();
        assert!(tokens.shared.1.try_recv().is_err());
        drop(fresh);
        assert!(tokens.shared.1.try_recv().is_ok());
        assert!(tokens.shared.1.try_recv().is_err());
    }

    #[test]
    fn an_expired_deadline_cannot_take_an_available_slot() {
        let tokens = test_pool(1);
        let error = acquire_on(&tokens, "test-already-expired".to_owned(), Instant::now())
            .err()
            .expect("expired admission must fail");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(tokens.shared.1.try_recv().is_ok());
    }
}
