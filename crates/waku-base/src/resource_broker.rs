//! All Goddard daemons transact against one durable, OS-locked host ledger.
//! No lease expiry can make a live process group or resident device disappear.
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;
use waku_protocol::boss::AdmissionBlocker;
use waku_protocol::resources::*;

use crate::request_timing::phase;

#[derive(Default, Deserialize, Serialize)]
struct Ledger {
    reservations: Vec<Reservation>,
}

struct LockedLedger {
    authority: File,
    ledger: Ledger,
}

impl Ledger {
    fn observed_device_owners(&self) -> impl Iterator<Item = Reservation> + '_ {
        self.reservations
            .iter()
            .filter(|row| {
                row.granted_at.is_some()
                    && row
                        .resources
                        .exclusive
                        .iter()
                        .any(|key| key.starts_with("ios:") || key.starts_with("android:"))
            })
            .cloned()
            .map(|mut row| {
                row.duration_seconds = 0;
                row.waiting_on = None;
                row
            })
    }
}

/// The answer to one daemon-owned admission try-grant: the model claim and
/// host set landed under one authority lock, or nothing did.
#[derive(Debug)]
pub struct AdmissionAttempt {
    /// The ticket is granted — fresh or an idempotent retry of a grant
    /// already held. A denied attempt holds nothing.
    pub granted: bool,
    /// Why the ticket could not take capacity this pass.
    pub blockers: Vec<AdmissionBlocker>,
    pub status: ResourceStatus,
}

pub struct Broker {
    root: PathBuf,
}
#[derive(Clone, Default)]
struct Observation {
    devices: Vec<String>,
    /// Device-class prefixes (`ios:`, `android:`) whose inventory probe
    /// failed or was skipped — requests naming them cannot be told apart
    /// from user-owned devices, so they stay parked. A failure in one
    /// class must not blind the other. `linux:` has no inventory probe,
    /// so it can never be blind.
    blind: Vec<String>,
    errors: Vec<String>,
}

impl Observation {
    fn unprobed() -> Self {
        Self {
            blind: vec!["ios:".into(), "android:".into()],
            errors: vec!["device inventory not probed".into()],
            ..Self::default()
        }
    }
}

/// Exclusive keys that draw on the shared `resident_devices` pool:
/// mobile simulators/emulators plus named Linux VMs. Other exclusive
/// names remain plain locks that consume no resident capacity.
fn resident_device(key: &str) -> bool {
    key.starts_with("ios:") || key.starts_with("android:") || key.starts_with("linux:")
}

/// Whether a resident key still proves live capacity after its
/// reservation ends — the inventory still lists it, or its class's probe
/// failed so it is conservatively retained.
fn retained_device(key: &str, observation: &Observation) -> bool {
    observation.devices.iter().any(|device| device == key)
        || observation
            .blind
            .iter()
            .any(|class| key.starts_with(class.as_str()))
}

impl Broker {
    pub fn host() -> Result<Self> {
        let root = waku_protocol::DaemonSettings::default_path()
            .parent()
            .context("Goddard home unavailable")?
            .join("resource-broker");
        Ok(Self { root })
    }

    /// A broker rooted anywhere — tests keep their own ledger rather than
    /// the host's.
    pub fn at(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn operate(&self, task: Uuid, operation: ResourceOperation) -> Result<ResourceStatus> {
        self.operate_for_turn(task, operation, None)
    }

    pub fn operate_for_turn(
        &self,
        task: Uuid,
        operation: ResourceOperation,
        turn_id: Option<Uuid>,
    ) -> Result<ResourceStatus> {
        #[cfg(not(unix))]
        bail!("resource workload supervision currently requires a Unix host");
        self.operate_with_inventory_policy(task, operation, turn_id)
    }

    fn operate_with_inventory_policy(
        &self,
        task: Uuid,
        operation: ResourceOperation,
        turn_id: Option<Uuid>,
    ) -> Result<ResourceStatus> {
        // A live observation spawns xcrun+ps probes, so it is reserved for
        // the ops that decide from the device inventory: acquisitions that
        // claim devices get a fresh one, and Status polls share a short
        // cache — a waiter's 500 ms poll must not serialize the authority
        // lock behind probe latency. Every other op reports "not probed":
        // an unknown observation keeps resident-device claims
        // conservatively and still blocks resident-device grants, which is
        // what `release_admission` already relies on.
        if operation.needs_fresh_inventory() {
            self.with_fresh_inventory(task, operation, turn_id, observe)
        } else {
            let observation = if matches!(operation, ResourceOperation::Status { .. }) {
                phase("broker.cachedObservation", cached_observation)
            } else {
                Observation::unprobed()
            };
            self.reconcile(task, operation, None, turn_id, observation)
        }
    }

    /// Cancel an exact attached reservation on behalf of an authenticated
    /// human client. The runner remains responsible for stopping its group.
    #[cfg(unix)]
    pub fn clear_lock(&self, id: Uuid) -> Result<ResourceStatus> {
        self.reconcile(
            Uuid::nil(),
            ResourceOperation::Status { id: None },
            Some(id),
            None,
            ready_observation(),
        )
    }

    #[cfg(not(unix))]
    pub fn clear_lock(&self, _id: Uuid) -> Result<ResourceStatus> {
        bail!("resource workload supervision currently requires a Unix host")
    }

    fn transaction(
        &self,
        task: Uuid,
        operation: ResourceOperation,
        observation: Observation,
    ) -> Result<ResourceStatus> {
        self.reconcile(task, operation, None, None, observation)
    }

    fn with_fresh_inventory(
        &self,
        task: Uuid,
        operation: ResourceOperation,
        turn_id: Option<Uuid>,
        mut observe: impl FnMut() -> Observation,
    ) -> Result<ResourceStatus> {
        // Keep fresh device claims ordered across daemons while the ledger
        // remains open to other transactions. A cached status, attach, or
        // release can change which workload owns an observed device.
        let _inventory = self.lock_file("inventory.lock", "broker.inventoryLock")?;
        let mut locked = self.lock_ledger()?;
        for _ in 0..2 {
            let owners: Vec<_> = locked.ledger.observed_device_owners().collect();
            drop(locked);
            let observation = observe();
            locked = self.lock_ledger()?;
            if locked.ledger.observed_device_owners().eq(owners) {
                return self.reconcile_locked(locked, task, operation, None, turn_id, observation);
            }
        }
        // Ownership kept changing. An Acquire can wait for its next status
        // observation, and an Admission may retry through its normal queue.
        self.reconcile_locked(
            locked,
            task,
            operation,
            None,
            turn_id,
            Observation::unprobed(),
        )
    }

    fn lock_file(&self, name: &str, timing: &'static str) -> Result<File> {
        crate::fs_ext::create_private_dir_all(&self.root)?;
        let path = self.root.join(name);
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)?;
        crate::fs_ext::restrict_to_owner(&path)?;
        phase(timing, || lock.lock()).with_context(|| format!("lock host resource file {name}"))?;
        Ok(lock)
    }

    fn lock_ledger(&self) -> Result<LockedLedger> {
        let authority = self.lock_file("authority.lock", "broker.authorityLock")?;
        let path = self.root.join("state.json");
        let ledger = phase("broker.ledgerRead", || read_json(&path))?.unwrap_or_default();
        Ok(LockedLedger { authority, ledger })
    }

    fn reconcile(
        &self,
        task: Uuid,
        operation: ResourceOperation,
        clear_lock: Option<Uuid>,
        turn_id: Option<Uuid>,
        observation: Observation,
    ) -> Result<ResourceStatus> {
        self.reconcile_locked(
            self.lock_ledger()?,
            task,
            operation,
            clear_lock,
            turn_id,
            observation,
        )
    }

    fn reconcile_locked(
        &self,
        LockedLedger {
            authority,
            mut ledger,
        }: LockedLedger,
        task: Uuid,
        operation: ResourceOperation,
        clear_lock: Option<Uuid>,
        turn_id: Option<Uuid>,
        observation: Observation,
    ) -> Result<ResourceStatus> {
        let path = self.root.join("state.json");
        let policy: ResourcePolicy = read_json(&self.root.join("policy.json"))?.unwrap_or_default();
        let before_poll = matches!(
            operation,
            ResourceOperation::Status { .. } | ResourceOperation::LeaseStatus { .. }
        )
        .then(|| ledger.reservations.clone());
        let now = now();
        // A failed or skipped probe retains only that class's resident claims.
        ledger.reservations.retain_mut(|r| {
            // A reanchored lease answers liveness through its surviving
            // owner, never the transacting daemon. Holder anchors that were
            // the daemon itself (admission tickets) move with the owner;
            // agent-acquired callers keep their own pid's liveness.
            let daemon_anchor = r.owner_pid.unwrap_or(r.daemon_pid);
            let holder_anchor = match r.owner_pid {
                Some(owner) if r.holder_pid == r.daemon_pid => owner,
                _ => r.holder_pid,
            };
            let holder_alive = waku_protocol::pid::is_alive(holder_anchor);
            if !waku_protocol::pid::is_alive(daemon_anchor) || !holder_alive {
                r.cancelled = true;
            }
            if r.granted_at.is_none() {
                return !r.cancelled && !r.released && r.deadline > now && holder_alive;
            }
            // A granted row whose runner died without stopping its
            // workload signals the orphaned group — the row is still
            // retained below while the group is alive, so capacity is
            // never freed early; only signalling is new.
            if !holder_alive
                && let Some(pid) = r.workload_pid
                && group_alive(pid)
            {
                reap_orphaned_workload(r, pid, now);
            }
            let live_work = r.workload_pid.is_some_and(group_alive);
            let live_device = r
                .resources
                .exclusive
                .iter()
                .any(|key| resident_device(key) && retained_device(key, &observation));
            if !live_work && (r.cancelled || r.released) && live_device {
                // A finished workload releases build/input capacity even when its
                // idle simulator service remains resident outside the process group.
                r.resources.native_builds = 0;
                r.resources.desktop_input = 0;
                r.resources
                    .exclusive
                    .retain(|key| resident_device(key) && retained_device(key, &observation));
                r.resources.resident_devices = r.resources.exclusive.len() as u32;
            }
            live_work || live_device || (!r.cancelled && !r.released && holder_alive)
        });
        if let Some(id) = clear_lock {
            if let Some(r) = ledger.reservations.iter_mut().find(|r| r.id == id) {
                anyhow::ensure!(
                    r.granted_at.is_some() && r.admission.is_none() && !r.resources.is_empty(),
                    "this reservation cannot be cleared as an attached workload"
                );
                let pid = r
                    .workload_pid
                    .context("this lock has no attached workload to stop")?;
                if group_alive(pid) {
                    anyhow::ensure!(
                        r.workload_started.is_some()
                            && crate::process_identity::start_time(pid as i32)
                                == r.workload_started,
                        "the attached workload identity could not be verified"
                    );
                }
                // The supervising runner observes this cancellation and stops
                // its own group while the child PID is still fenced by wait().
                r.cancelled = true;
                r.released = true;
            }
        }
        let request_id;
        let mut borrowed = false;
        let mut denied_blockers = Vec::new();
        match operation {
            ResourceOperation::Acquire {
                mut resources,
                purpose,
                holder_pid,
                wait_seconds,
                parent,
            } => {
                validate(&mut resources, &policy)?;
                if purpose.trim().is_empty() || purpose.len() > 512 {
                    bail!("purpose must contain 1–512 bytes");
                }
                if holder_pid <= 1
                    || holder_pid > i32::MAX as u32
                    || !waku_protocol::pid::is_alive(holder_pid)
                {
                    bail!("reservation holder is not alive");
                }
                if wait_seconds > 86400 {
                    bail!("wait_seconds must be at most 86400");
                }
                // A granted parent with an empty set — a model-claim-only
                // admission ticket — holds nothing a subset could borrow,
                // so the request falls through to a top-level acquisition.
                let borrows = match parent {
                    Some(id) => {
                        let r = ledger
                            .reservations
                            .iter()
                            .find(|r| {
                                r.id == id
                                    && r.task == task
                                    && (r.turn_id.is_none() || r.turn_id == turn_id)
                            })
                            .context("parent reservation is not owned by this task")?;
                        if r.cancelled
                            || r.released
                            || r.granted_at.is_none()
                            || (!r.resources.is_empty() && !subset(&resources, &r.resources))
                        {
                            bail!(
                                "nested reservation must use an active parent's resource subset; acquire the full set at the outermost command"
                            );
                        }
                        (!r.resources.is_empty()).then_some(id)
                    }
                    None => None,
                };
                // A completed command leaves an idle turn claim. Check it out
                // for this caller so it gets its own supervised process group.
                let idle = ledger.reservations.iter_mut().find(|r| {
                    turn_id.is_some()
                        && r.turn_id == turn_id
                        && r.task == task
                        && r.granted_at.is_some()
                        && !r.cancelled
                        && !r.released
                        && r.holder_pid == r.daemon_pid
                        && borrows.is_none_or(|id| id == r.id)
                        && subset(&resources, &r.resources)
                });
                if let Some(r) = idle {
                    r.holder_pid = holder_pid;
                    r.purpose = purpose;
                    request_id = Some(r.id);
                } else if let Some(id) = borrows {
                    request_id = Some(id);
                    borrowed = true;
                } else {
                    // A turn cannot queue behind its own request. A new turn
                    // can wait for an earlier turn's cleanup to finish.
                    if ledger.reservations.iter().any(|r| {
                        r.task == task
                            && (r.turn_id.is_none() || r.turn_id == turn_id)
                            && (r.granted_at.is_some() || r.turn_id.is_some())
                            && !r.released
                            && !r.cancelled
                            && !r.resources.is_empty()
                    }) {
                        bail!(
                            "task already holds resources; pass parent for subset reuse or release before acquiring a new set"
                        );
                    }
                    let id = Uuid::new_v4();
                    request_id = Some(id);
                    ledger.reservations.push(Reservation {
                        id,
                        task,
                        purpose,
                        resources,
                        holder_pid,
                        daemon_pid: std::process::id(),
                        turn_id,
                        owner_pid: None,
                        workload_pid: None,
                        workload_started: None,
                        reap_signalled_at: None,
                        requested_at: now,
                        duration_seconds: 0,
                        deadline: now + u64::from(wait_seconds),
                        granted_at: None,
                        cancelled: false,
                        released: false,
                        admission: None,
                        waiting_on: None,
                    });
                }
            }
            ResourceOperation::Admission {
                id,
                mut resources,
                purpose,
                claim,
            } => {
                if let Some(existing) = ledger
                    .reservations
                    .iter()
                    .find(|r| r.id == id && r.task == task)
                {
                    // A retry after a lost response or a daemon restart:
                    // the ticket's claims are already held — re-issue is a
                    // no-op. A settled id belongs to a stale generation and
                    // must never revive.
                    if existing.cancelled || existing.released {
                        bail!("admission ticket {id} was already released");
                    }
                    request_id = Some(id);
                } else {
                    validate_admission(&mut resources, &policy, &claim)?;
                    if purpose.trim().is_empty() || purpose.len() > 512 {
                        bail!("purpose must contain 1–512 bytes");
                    }
                    denied_blockers = admission_blockers(
                        &resources,
                        &claim,
                        task,
                        &ledger,
                        &policy,
                        &observation,
                    );
                    if denied_blockers.is_empty() {
                        ledger.reservations.push(Reservation {
                            id,
                            task,
                            purpose,
                            resources,
                            holder_pid: std::process::id(),
                            daemon_pid: std::process::id(),
                            turn_id: None,
                            owner_pid: None,
                            workload_pid: None,
                            workload_started: None,
                            reap_signalled_at: None,
                            requested_at: now,
                            duration_seconds: 0,
                            // Granted rows ignore the deadline; it exists
                            // only for parked Acquire requests.
                            deadline: now,
                            granted_at: Some(now),
                            cancelled: false,
                            released: false,
                            admission: Some(claim),
                            waiting_on: None,
                        });
                        request_id = Some(id);
                    } else {
                        // Denied admissions hold nothing — the daemon's
                        // queue owns ordering, not the ledger.
                        request_id = Some(id);
                    }
                }
            }
            ResourceOperation::Attach { id, workload_pid } => {
                let r = owned(&mut ledger, task, id)?;
                if r.cancelled
                    || r.released
                    || r.granted_at.is_none()
                    || r.workload_pid.is_some()
                    || (r.turn_id.is_some()
                        && (r.turn_id != turn_id || r.holder_pid == r.daemon_pid))
                {
                    bail!("reservation is not available to attach a workload");
                }
                if workload_pid <= 1 || workload_pid > i32::MAX as u32 || !group_alive(workload_pid)
                {
                    bail!("workload process group is not alive");
                }
                r.workload_pid = Some(workload_pid);
                r.workload_started = crate::process_identity::start_time(workload_pid as i32);
                request_id = Some(id);
            }
            ResourceOperation::Finish { id, holder_pid } => {
                let r = owned(&mut ledger, task, id)?;
                anyhow::ensure!(
                    turn_id.is_some()
                        && r.turn_id == turn_id
                        && r.holder_pid == holder_pid
                        && r.granted_at.is_some()
                        && !r.cancelled
                        && !r.released,
                    "reservation is no longer held by this turn and caller"
                );
                anyhow::ensure!(
                    !r.workload_pid.is_some_and(group_alive),
                    "reservation still has a live workload"
                );
                r.workload_pid = None;
                r.workload_started = None;
                r.holder_pid = r.daemon_pid;
                request_id = Some(id);
            }
            ResourceOperation::Reanchor { id, owner_pid } => {
                let r = owned(&mut ledger, task, id)?;
                if r.cancelled || r.released || r.turn_id.is_some() {
                    bail!("reservation is not live");
                }
                if owner_pid <= 1
                    || owner_pid > i32::MAX as u32
                    || !waku_protocol::pid::is_alive(owner_pid)
                {
                    bail!("reservation anchor is not alive");
                }
                r.owner_pid = Some(owner_pid);
                request_id = Some(id);
            }
            ResourceOperation::Release { id } | ResourceOperation::Cancel { id } => {
                let r = owned(&mut ledger, task, id)?;
                r.cancelled = true;
                r.released = true;
                request_id = Some(id);
            }
            ResourceOperation::Status { id } => {
                if let Some(id) = id
                    && let Some(r) = ledger.reservations.iter().find(|r| r.id == id)
                    && r.task != task
                {
                    bail!("reservation is not owned by this task");
                }
                request_id = id.or(clear_lock);
            }
            ResourceOperation::LeaseStatus { id } => {
                let _ = owned(&mut ledger, task, id)?;
                request_id = Some(id);
            }
        }
        schedule(&mut ledger, &policy, &observation, now);
        // Polls can grant waiters, prune dead rows, or record orphan
        // reaping. Persist those changes before replying. Polls that
        // only refresh elapsed time and wait descriptions need no write.
        let persist = before_poll.is_none_or(|before| before != ledger.reservations);
        for reservation in &mut ledger.reservations {
            reservation.duration_seconds =
                now.saturating_sub(reservation.granted_at.unwrap_or(reservation.requested_at));
        }
        let external_devices: Vec<String> = observation
            .devices
            .iter()
            .filter(|device| {
                !ledger
                    .reservations
                    .iter()
                    .any(|r| r.granted_at.is_some() && r.resources.exclusive.contains(device))
            })
            .cloned()
            .collect();
        for index in 0..ledger.reservations.len() {
            let reservation = &ledger.reservations[index];
            let waiting_on = (reservation.granted_at.is_none()
                && !reservation.cancelled
                && !reservation.released)
                .then(|| {
                    wait_reason(
                        reservation,
                        index,
                        &ledger,
                        &policy,
                        &observation,
                        &external_devices,
                    )
                });
            ledger.reservations[index].waiting_on = waiting_on;
        }
        if persist {
            // Rename under a stable separate lock: a killed writer leaves either old or new complete JSON.
            phase("broker.ledgerFlush", || -> Result<()> {
                let temporary = self.root.join("state.next");
                let bytes = serde_json::to_vec(&ledger)?;
                fs::write(&temporary, bytes)?;
                crate::fs_ext::restrict_to_owner(&temporary)?;
                // FlushFileBuffers needs GENERIC_WRITE on Windows.
                OpenOptions::new()
                    .write(true)
                    .open(&temporary)?
                    .sync_all()?;
                fs::rename(&temporary, &path)?;
                Ok(())
            })?;
        }
        // Even an unchanged poll can be the first reader after a writer
        // died between rename and directory sync. Make that rename
        // durable before returning the state to a caller.
        phase("broker.ledgerDirectorySync", || {
            crate::fs_ext::sync_dir(&self.root)
        })?;
        drop(authority);
        Ok(ResourceStatus {
            lease_status_supported: true,
            policy,
            reservations: ledger.reservations,
            external_devices,
            observation_errors: observation.errors,
            request_id,
            borrowed,
            admission_blockers: denied_blockers,
        })
    }

    /// Validate a declared set against the current policy without holding
    /// or granting anything — submission-time checks use it; a later
    /// policy change never turns a granted reservation invalid.
    pub fn validate_set(&self, resources: &ResourceSet) -> Result<()> {
        validate_set(&mut resources.clone(), &self.policy()?)
    }

    /// The host capacity policy the ledger currently transacts under.
    pub fn policy(&self) -> Result<ResourcePolicy> {
        crate::fs_ext::create_private_dir_all(&self.root)?;
        Ok(read_json(&self.root.join("policy.json"))?.unwrap_or_default())
    }

    /// Replace the host capacity policy under the authority lock — the
    /// same serialized writer the ledger uses, so a policy write can never
    /// interleave with a grant decision.
    pub fn set_policy(&self, policy: &ResourcePolicy) -> Result<()> {
        crate::fs_ext::create_private_dir_all(&self.root)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.root.join("authority.lock"))?;
        crate::fs_ext::restrict_to_owner(&self.root.join("authority.lock"))?;
        lock.lock().context("lock host resource authority")?;
        let path = self.root.join("policy.json");
        let temporary = self.root.join("policy.next");
        let bytes = serde_json::to_vec(policy)?;
        fs::write(&temporary, bytes)?;
        crate::fs_ext::restrict_to_owner(&temporary)?;
        // FlushFileBuffers needs GENERIC_WRITE on Windows — a read-only
        // File::open fails there with access denied.
        OpenOptions::new()
            .write(true)
            .open(&temporary)?
            .sync_all()?;
        fs::rename(&temporary, &path)?;
        crate::fs_ext::sync_dir(&self.root)?;
        drop(lock);
        Ok(())
    }

    /// Daemon-owned admission try-grant: claim a model slot and the
    /// declared host set atomically under the authority lock. A denied
    /// attempt writes no ledger entry — ordering stays in the daemon's
    /// queue — while retrying an already-granted `id` answers granted, so
    /// restart reconciliation re-issues tickets idempotently.
    pub fn try_admission(
        &self,
        task: Uuid,
        id: Uuid,
        resources: ResourceSet,
        purpose: String,
        claim: AdmissionClaim,
    ) -> Result<AdmissionAttempt> {
        let status = self.operate_with_inventory_policy(
            task,
            ResourceOperation::Admission {
                id,
                resources,
                purpose,
                claim,
            },
            None,
        )?;
        let granted = status
            .reservations
            .iter()
            .any(|r| r.id == id && r.granted_at.is_some());
        Ok(AdmissionAttempt {
            granted,
            blockers: status.admission_blockers.clone(),
            status,
        })
    }

    /// Release an admission ticket's claims — `Release` semantics under
    /// the ticket's owning task id. Missing or already-settled
    /// reservations are a no-op so recovery can call it unconditionally.
    pub fn release_admission(&self, task: Uuid, id: Uuid) {
        let _ = self.transaction(
            task,
            ResourceOperation::Release { id },
            Observation::unprobed(),
        );
    }

    /// Cancel exact requests captured when a turn or runtime ended, so a
    /// later turn of the same task is unaffected by this delayed worker.
    pub fn cancel_owned_async(self, task: Uuid, ids: Vec<Uuid>) {
        let _ = std::thread::Builder::new()
            .name("resource-owner-exit".into())
            .spawn(move || {
                for id in ids {
                    let _ = self.transaction(
                        task,
                        ResourceOperation::Cancel { id },
                        Observation::unprobed(),
                    );
                }
            });
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes).with_context(|| {
            format!("invalid broker file {} (left intact)", path.display())
        })?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn owned(ledger: &mut Ledger, task: Uuid, id: Uuid) -> Result<&mut Reservation> {
    ledger
        .reservations
        .iter_mut()
        .find(|r| r.id == id && r.task == task)
        .context("reservation is not owned by this task")
}
fn subset(a: &ResourceSet, b: &ResourceSet) -> bool {
    a.exclusive.iter().all(|key| b.exclusive.contains(key))
        && a.resident_devices <= b.resident_devices
        && a.native_builds <= b.native_builds
        && a.desktop_input <= b.desktop_input
}
fn validate(r: &mut ResourceSet, policy: &ResourcePolicy) -> Result<()> {
    validate_set(r, policy)?;
    if r.exclusive.is_empty() && r.native_builds == 0 && r.desktop_input == 0 {
        bail!("request must name at least one resource");
    }
    Ok(())
}

/// An admission's host set is allowed to be empty — the model claim alone
/// is a valid ticket — but anything declared still has to be a legal,
/// in-policy set.
fn validate_admission(
    r: &mut ResourceSet,
    policy: &ResourcePolicy,
    claim: &AdmissionClaim,
) -> Result<()> {
    validate_set(r, policy)?;
    if claim.provider.trim().is_empty() || claim.model.trim().is_empty() {
        bail!("admission claims need a resolved provider and model");
    }
    if claim.live_limit > claim.hard_cap {
        bail!("admission claim live limit cannot exceed its hard cap");
    }
    Ok(())
}

fn validate_set(r: &mut ResourceSet, policy: &ResourcePolicy) -> Result<()> {
    for key in &mut r.exclusive {
        if let Some(id) = key.strip_prefix("ios:") {
            *key = format!(
                "ios:{}",
                Uuid::parse_str(id)
                    .context("iOS resource must name a simulator UUID")?
                    .to_string()
                    .to_uppercase()
            );
        } else if key == "android:" {
            bail!("Android resource must name an AVD");
        } else if key == "linux:" {
            bail!("Linux resource must name a VM");
        }
    }
    r.exclusive.sort();
    r.exclusive.dedup();
    if r.exclusive.len() > 32
        || r.exclusive
            .iter()
            .any(|key| key.trim().is_empty() || key.len() > 256)
    {
        bail!("exclusive resource names must contain 1–256 bytes (at most 32 names)");
    }
    let devices = r.exclusive.iter().filter(|s| resident_device(s)).count() as u32;
    if devices != r.resident_devices {
        bail!(
            "resident_devices must equal the number of ios:<UDID>/android:<AVD>/linux:<name> exclusive resources"
        );
    }
    if r.resident_devices > policy.resident_devices
        || r.native_builds > policy.native_builds
        || r.desktop_input > policy.desktop_input
    {
        bail!("request exceeds host capacity policy");
    }
    Ok(())
}

/// Why one admission try-grant cannot take capacity under the authority
/// lock — the model claim against other granted claims, and the host set
/// against the ledger, policy, and live device inventory. Granting an
/// admission that would leave an earlier parked `Acquire` still blocked
/// on the same resources also denies: admissions never starve the
/// broker's FIFO clients.
///
/// The requesting task's own granted claims stay out of the count: a
/// daemon re-admission under a fresh id is a swap that releases the old
/// reservation on grant, so counting it against itself could never
/// succeed under a saturated cap.
fn admission_blockers(
    request: &ResourceSet,
    claim: &AdmissionClaim,
    task: Uuid,
    ledger: &Ledger,
    policy: &ResourcePolicy,
    observation: &Observation,
) -> Vec<AdmissionBlocker> {
    let mut blockers = Vec::new();
    let used = ledger
        .reservations
        .iter()
        .filter(|r| {
            r.task != task
                && r.granted_at.is_some()
                && !r.released
                && !r.cancelled
                && r.admission.as_ref().is_some_and(|held| {
                    held.daemon == claim.daemon
                        && held.provider == claim.provider
                        && held.model == claim.model
                })
        })
        .count() as u32;
    let cap = if claim.allow_burst {
        claim.hard_cap
    } else {
        claim.live_limit
    };
    if used >= cap {
        blockers.push(AdmissionBlocker::ModelLimit { used, limit: cap });
    }
    if blocked(request, ledger, policy, observation, Some(task), 0) {
        blockers.push(AdmissionBlocker::HostResources {
            detail: "host capacity is occupied".into(),
        });
    } else if !claim.skip_wait_order
        && blocked(
            request,
            ledger,
            policy,
            observation,
            Some(task),
            ledger.reservations.len(),
        )
    {
        blockers.push(AdmissionBlocker::HostResources {
            detail: "an earlier resource request is waiting for the same capacity".into(),
        });
    }
    blockers
}

/// Whether two sets contend for the same capacity — an identical
/// exclusive key or a draw on the same counted pool.
fn shares_capacity(a: &ResourceSet, b: &ResourceSet) -> bool {
    a.exclusive.iter().any(|key| b.exclusive.contains(key))
        || (a.resident_devices > 0 && b.resident_devices > 0)
        || (a.native_builds > 0 && b.native_builds > 0)
        || (a.desktop_input > 0 && b.desktop_input > 0)
}

/// Whether the request names a device that cannot grant this pass — it
/// is running outside the ledger (`external`), or its class's inventory
/// probe failed (`blind`) so we cannot prove it free. Only the named
/// class's failure blinds a request: an Android probe error never stalls
/// an iOS claim, nor vice versa.
fn device_unavailable(
    request: &ResourceSet,
    external: &[String],
    observation: &Observation,
) -> bool {
    if request.resident_devices == 0 {
        return false;
    }
    request.exclusive.iter().any(|key| {
        external.contains(key)
            || observation
                .blind
                .iter()
                .any(|class| key.starts_with(class.as_str()))
    })
}

/// The portion of a parked waiter's set that still reserves capacity —
/// counted pools and exclusive keys it could actually grant on. A claim
/// on a device that cannot grant this pass (running outside the ledger,
/// or hidden by a failed probe) is released so a satisfiable request
/// behind it bypasses instead of starving; the waiter's counted pools
/// keep their place in line since capacity protection is what stops a
/// flood of small requests from starving the head forever.
fn claimable_while_waiting(
    resources: &ResourceSet,
    external: &[String],
    observation: &Observation,
) -> ResourceSet {
    let mut claimable = resources.clone();
    let before = claimable.exclusive.len();
    claimable.exclusive.retain(|key| {
        !external.contains(key)
            && !observation
                .blind
                .iter()
                .any(|class| key.starts_with(class.as_str()))
    });
    let dropped = (before - claimable.exclusive.len()) as u32;
    claimable.resident_devices = claimable.resident_devices.saturating_sub(dropped);
    claimable
}

fn schedule(ledger: &mut Ledger, policy: &ResourcePolicy, observation: &Observation, now: u64) {
    for index in 0..ledger.reservations.len() {
        let r = &ledger.reservations[index];
        if r.granted_at.is_some() || r.cancelled || r.released {
            continue;
        }
        // Earlier waiters reserve their full sets in the capacity calculation,
        // but do not prevent later requests from using spare or unrelated pools.
        // They still hold nothing until their atomic set can actually grant.
        if blocked(&r.resources, ledger, policy, observation, None, index) {
            continue;
        }
        ledger.reservations[index].granted_at = Some(now);
    }
}
/// Whether `request` cannot grant now. `exclude` names a task whose own
/// granted claims should not count — a re-admission swap releases them
/// on grant, so they are not part of the capacity the request competes
/// for. `queued_before` also protects the capacity needed by earlier
/// waiters, allowing later requests to use only the remaining capacity.
fn blocked(
    request: &ResourceSet,
    ledger: &Ledger,
    policy: &ResourcePolicy,
    observation: &Observation,
    exclude: Option<Uuid>,
    queued_before: usize,
) -> bool {
    let held: Vec<_> = ledger
        .reservations
        .iter()
        .filter(|r| r.granted_at.is_some() && Some(r.task) != exclude)
        .collect();
    let external: Vec<String> = observation
        .devices
        .iter()
        .filter(|key| !held.iter().any(|r| r.resources.exclusive.contains(*key)))
        .cloned()
        .collect();
    // An external device conflicts only with a request for that same
    // exclusive key. It is user-owned, so it does not consume our shared
    // resident-device capacity.
    if device_unavailable(request, &external, observation) {
        return true;
    }
    // Earlier waiters keep only the claims they could spend this pass —
    // a head parked on an unavailable device yields the device slot so
    // satisfiable requests behind it grant instead of starving.
    let reduced: Vec<ResourceSet> = ledger.reservations[..queued_before]
        .iter()
        .filter(|r| r.granted_at.is_none() && !r.cancelled && !r.released)
        .map(|r| claimable_while_waiting(&r.resources, &external, observation))
        .collect();
    let claims = held.iter().map(|r| &r.resources).chain(reduced.iter());
    request.exclusive.iter().any(|key| {
        claims
            .clone()
            .any(|resources| resources.exclusive.contains(key))
    }) || request.resident_devices > 0
        && (u64::from(request.resident_devices)
            + claims
                .clone()
                .map(|resources| u64::from(resources.resident_devices))
                .sum::<u64>()
            > u64::from(policy.resident_devices))
        || request.native_builds > 0
            && (u64::from(request.native_builds)
                + claims
                    .clone()
                    .map(|resources| u64::from(resources.native_builds))
                    .sum::<u64>()
                > u64::from(policy.native_builds))
        || request.desktop_input > 0
            && (u64::from(request.desktop_input)
                + claims
                    .map(|resources| u64::from(resources.desktop_input))
                    .sum::<u64>()
                > u64::from(policy.desktop_input))
}

/// Why a parked reservation cannot grant this pass — the named device's
/// availability first since it is what a user can fix, then the granted
/// row holding an identical exclusive key, then the earlier reservation
/// whose claims stand ahead, then each exhausted capacity pool with the
/// reservations holding it. Stamped on the reservation as `waiting_on`
/// so `resource status` names the wait instead of a bare queue position.
fn wait_reason(
    reservation: &Reservation,
    position: usize,
    ledger: &Ledger,
    policy: &ResourcePolicy,
    observation: &Observation,
    external: &[String],
) -> String {
    let resources = &reservation.resources;
    if resources.resident_devices > 0 {
        if resources.exclusive.iter().any(|key| {
            observation
                .blind
                .iter()
                .any(|class| key.starts_with(class.as_str()))
        }) {
            return "device inventory could not be probed".into();
        }
        if let Some(device) = resources
            .exclusive
            .iter()
            .find(|key| external.contains(key))
        {
            return format!("device {device} is running outside Goddard");
        }
    }
    if let Some((key, holder)) = resources.exclusive.iter().find_map(|key| {
        ledger
            .reservations
            .iter()
            .find(|held| held.granted_at.is_some() && held.resources.exclusive.contains(key))
            .map(|held| (key, held))
    }) {
        return format!("device {key} held by {}", holder_label(holder, observation));
    }
    if let Some(earlier) = ledger.reservations[..position].iter().find(|earlier| {
        earlier.granted_at.is_none()
            && !earlier.cancelled
            && !earlier.released
            && shares_capacity(&earlier.resources, resources)
    }) {
        return format!("queued behind an earlier reservation ({})", earlier.id);
    }
    let mut exhausted = Vec::new();
    let mut report = |name: &str, requested: u32, limit: u32, count: fn(&ResourceSet) -> u32| {
        if requested == 0 {
            return;
        }
        let holders: Vec<&Reservation> = ledger
            .reservations
            .iter()
            .filter(|held| held.granted_at.is_some() && count(&held.resources) > 0)
            .collect();
        let used: u64 = holders
            .iter()
            .map(|held| u64::from(count(&held.resources)))
            .sum();
        if u64::from(requested) + used > u64::from(limit) {
            let names = holders
                .iter()
                .map(|held| holder_label(held, observation))
                .collect::<Vec<_>>()
                .join(", ");
            exhausted.push(format!("{name} {used}/{limit} held by {names}"));
        }
    };
    report(
        "resident devices",
        resources.resident_devices,
        policy.resident_devices,
        |r| r.resident_devices,
    );
    report(
        "native builds",
        resources.native_builds,
        policy.native_builds,
        |r| r.native_builds,
    );
    report(
        "desktop input",
        resources.desktop_input,
        policy.desktop_input,
        |r| r.desktop_input,
    );
    if !exhausted.is_empty() {
        return exhausted.join("; ");
    }
    "host capacity".into()
}

/// The `task <id>` handle a wait reason gives a granted row, extended for
/// settled rows that still hold capacity: a released row retained by its
/// live workload process group, or by a device the inventory still lists.
fn holder_label(r: &Reservation, observation: &Observation) -> String {
    let mut label = format!("task {}", r.task);
    if r.cancelled || r.released {
        if let Some(pid) = r.workload_pid.filter(|pid| group_alive(*pid)) {
            label.push_str(&format!(
                " (released; workload process group {pid} still running)"
            ));
        } else if let Some(key) = r
            .resources
            .exclusive
            .iter()
            .find(|key| resident_device(key) && retained_device(key, observation))
        {
            label.push_str(&format!(" (released; device {key} retained)"));
        }
    }
    label
}

/// Stop an orphaned workload process group: the `resource run` runner
/// normally SIGTERMs its own group before exiting (waku-agent), but a
/// holder that dies uncatchably — provider teardown — never gets the
/// chance, and the orphaned group would pin its capacity forever. The
/// broker SIGTERMs the group, then escalates to SIGKILL about two
/// seconds later on a subsequent transaction.
///
/// Every signal is fenced by the group leader's kernel birth stamp
/// recorded at `Attach`: a leader whose stamp differs, or a row written
/// before stamps existed, is never signalled. When the leader is gone
/// but the group still lives, POSIX never reassigns a group ID while
/// the group exists, so the group is provably the orphan. Capacity is
/// still held until the group actually exits — signalling never frees
/// it early.
#[cfg(unix)]
fn reap_orphaned_workload(r: &mut Reservation, pid: u32, now: u64) {
    // Legacy rows carry no recorded stamp: without a fence there is no
    // safe signal, so the orphan is left alone.
    if r.workload_started.is_none() {
        return;
    }
    match crate::process_identity::start_time(pid as i32) {
        // A live leader must be the exact process that was attached.
        Some(stamp) if Some(stamp) == r.workload_started => {}
        // The leader is gone or its stamp unreadable. If the leader
        // still exists the PID may have been reused — no signal.
        _ if waku_protocol::pid::is_alive(pid) => return,
        // Leader gone, group alive: the group ID still names our orphan.
        _ => {}
    }
    match r.reap_signalled_at {
        None => {
            unsafe {
                libc::kill(-(pid as i32), libc::SIGTERM);
            }
            r.reap_signalled_at = Some(now);
        }
        Some(signalled) if now >= signalled + 2 => unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        },
        _ => {}
    }
}
#[cfg(not(unix))]
fn reap_orphaned_workload(r: &mut Reservation, pid: u32, now: u64) {
    let _ = (r, pid, now);
}

#[cfg(unix)]
fn group_alive(pid: u32) -> bool {
    if pid <= 1 || pid > i32::MAX as u32 {
        return false;
    }
    let result = unsafe { libc::kill(-(pid as i32), 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}
#[cfg(not(unix))]
fn group_alive(pid: u32) -> bool {
    waku_protocol::pid::is_alive(pid)
}

// Read-only probes are bounded, run on request workers, and never stop/boot devices.
fn probe(program: &str, args: &[&str]) -> Result<Vec<u8>> {
    use std::{
        io::Read,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    let mut child = Command::new(program)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = child.stdout.take().context("probe stdout unavailable")?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout
            .take(1024 * 1024)
            .read_to_end(&mut bytes)
            .map(|_| bytes)
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(status) = child.try_wait()? {
            let bytes = reader
                .join()
                .map_err(|_| anyhow::anyhow!("device probe reader failed"))??;
            if !status.success() {
                bail!("device probe failed");
            }
            return Ok(bytes);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("device probe timed out");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
/// Status pollers share one fresh-enough probe per process — the cache is
/// evaluated before the authority lock, so waiting callers cannot queue
/// xcrun+ps subprocesses inside it.
const OBSERVATION_TTL: Duration = Duration::from_secs(2);
static OBSERVATION_CACHE: parking_lot::Mutex<Option<(Instant, Observation)>> =
    parking_lot::Mutex::new(None);

fn cached_observation() -> Observation {
    let mut cache = OBSERVATION_CACHE.lock();
    if let Some((probed_at, observation)) = cache.as_ref()
        && probed_at.elapsed() < OBSERVATION_TTL
    {
        return observation.clone();
    }
    let observation = observe();
    *cache = Some((Instant::now(), observation.clone()));
    observation
}

fn ready_observation() -> Observation {
    OBSERVATION_CACHE
        .try_lock()
        .and_then(|cache| {
            let (probed_at, observation) = cache.as_ref()?;
            (probed_at.elapsed() < OBSERVATION_TTL).then(|| observation.clone())
        })
        .unwrap_or_else(Observation::unprobed)
}

fn observe() -> Observation {
    phase("broker.deviceProbe", observe_devices)
}

fn observe_devices() -> Observation {
    let mut observation = Observation::default();
    #[cfg(target_os = "macos")]
    if Path::new("/usr/bin/xcrun").exists() {
        match probe(
            "/usr/bin/xcrun",
            &["simctl", "list", "devices", "booted", "--json"],
        )
        .and_then(|bytes| Ok(serde_json::from_slice::<serde_json::Value>(&bytes)?))
        {
            Ok(value) => {
                if let Some(devices) = value.get("devices").and_then(|v| v.as_object()) {
                    for device in devices.values().filter_map(|v| v.as_array()).flatten() {
                        if device.get("state").and_then(|v| v.as_str()) == Some("Booted")
                            && let Some(id) = device.get("udid").and_then(|v| v.as_str())
                        {
                            observation.devices.push(format!("ios:{id}"));
                        }
                    }
                } else {
                    observation.blind.push("ios:".into());
                    observation
                        .errors
                        .push("iOS device inventory unavailable".into());
                }
            }
            Err(_) => {
                observation.blind.push("ios:".into());
                observation
                    .errors
                    .push("iOS device inventory unavailable; resident acquisitions blocked".into());
            }
        }
    }
    #[cfg(unix)]
    match probe("/bin/ps", &["-axo", "comm=,args="]) {
        Ok(bytes) => observation
            .devices
            .extend(android_devices(&String::from_utf8_lossy(&bytes))),
        Err(_) => {
            observation.blind.push("android:".into());
            observation.errors.push(
                "Android process inventory unavailable; resident acquisitions blocked".into(),
            );
        }
    }
    observation.devices.sort();
    observation.devices.dedup();
    observation
}
fn android_devices(processes: &str) -> Vec<String> {
    processes
        .lines()
        .filter_map(|line| {
            let words: Vec<_> = line.split_whitespace().collect();
            let executable = Path::new(*words.first()?).file_name()?.to_str()?;
            if executable != "emulator" && !executable.starts_with("qemu-system-") {
                return None;
            }
            let avd = words
                .windows(2)
                .find(|pair| pair[0] == "-avd")
                .map(|pair| pair[1])
                .or_else(|| words.iter().find_map(|word| word.strip_prefix('@')));
            // Unknown emulator still consumes capacity; never assume it is ours.
            Some(format!("android:{}", avd.unwrap_or("unknown")))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        process::{Child, Command},
        sync::{Arc, Barrier},
    };

    // Shared with the Go broker: changes to the scheduler must preserve the
    // same capacity decisions in both implementations.
    #[test]
    fn go_scheduler_compatibility_fixtures() {
        #[derive(Deserialize)]
        struct FixtureObservation {
            devices: Vec<String>,
            blind: Vec<String>,
        }
        #[derive(Deserialize)]
        struct Fixture {
            name: String,
            policy: ResourcePolicy,
            rows: Vec<Reservation>,
            observation: FixtureObservation,
            expected: Vec<bool>,
        }
        let fixtures: Vec<Fixture> = serde_json::from_str(include_str!(
            "../../../daemon-go/internal/resourcebroker/testdata/scheduling.json"
        ))
        .unwrap();
        for fixture in fixtures {
            let mut ledger = Ledger {
                reservations: fixture.rows,
            };
            let observation = Observation {
                devices: fixture.observation.devices,
                blind: fixture.observation.blind,
                errors: Vec::new(),
            };
            schedule(&mut ledger, &fixture.policy, &observation, 42);
            let actual: Vec<_> = ledger
                .reservations
                .iter()
                .map(|r| r.granted_at.is_some())
                .collect();
            assert_eq!(actual, fixture.expected, "{}", fixture.name);
        }
    }

    #[test]
    fn go_broker_schema_compatibility_fixtures() {
        #[derive(Deserialize)]
        struct Fixture {
            name: String,
            kind: String,
            data: String,
            valid: bool,
        }
        let fixtures: Vec<Fixture> = serde_json::from_str(include_str!(
            "../../../daemon-go/internal/resourcebroker/testdata/schema.json"
        ))
        .unwrap();
        for fixture in fixtures {
            let valid = match fixture.kind.as_str() {
                "ledger" => serde_json::from_str::<Ledger>(&fixture.data).is_ok(),
                "policy" => serde_json::from_str::<ResourcePolicy>(&fixture.data).is_ok(),
                _ => panic!("invalid fixture kind"),
            };
            assert_eq!(valid, fixture.valid, "{}", fixture.name);
        }
    }

    #[test]
    #[cfg(unix)]
    fn go_broker_retention_compatibility_fixtures() {
        #[derive(Deserialize)]
        struct FixtureObservation {
            devices: Vec<String>,
            blind: Vec<String>,
        }
        #[derive(Deserialize)]
        struct Fixture {
            name: String,
            row: Reservation,
            observation: FixtureObservation,
            kept: bool,
            cancelled: bool,
            resources: ResourceSet,
        }
        let fixtures: Vec<Fixture> = serde_json::from_str(include_str!(
            "../../../daemon-go/internal/resourcebroker/testdata/retention.json"
        ))
        .unwrap();
        let pid = |value| match value {
            11 => std::process::id(),
            12 => i32::MAX as u32,
            13 => unsafe { libc::getpgrp() as u32 },
            _ => panic!("unknown fixture process"),
        };
        for fixture in fixtures {
            let h = Harness::new();
            let mut row = fixture.row;
            row.holder_pid = pid(row.holder_pid);
            row.daemon_pid = pid(row.daemon_pid);
            row.owner_pid = row.owner_pid.map(pid);
            row.workload_pid = row.workload_pid.map(pid);
            let task = row.task;
            fs::create_dir_all(&h.broker.root).unwrap();
            fs::write(
                h.broker.root.join("state.json"),
                serde_json::to_vec(&Ledger {
                    reservations: vec![row],
                })
                .unwrap(),
            )
            .unwrap();
            let status = h
                .broker
                .transaction(
                    task,
                    ResourceOperation::Status { id: None },
                    Observation {
                        devices: fixture.observation.devices,
                        blind: fixture.observation.blind,
                        errors: Vec::new(),
                    },
                )
                .unwrap();
            assert_eq!(
                !status.reservations.is_empty(),
                fixture.kept,
                "{}",
                fixture.name
            );
            if let Some(row) = status.reservations.first() {
                assert_eq!(row.cancelled, fixture.cancelled, "{}", fixture.name);
                assert_eq!(row.resources, fixture.resources, "{}", fixture.name);
            }
        }
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[ignore = "requires Go toolchain"]
    fn go_broker_process_identity_matches_rust() {
        let pid = std::process::id();
        let expected = crate::process_identity::start_time(pid as i32).unwrap();
        let output = Command::new("go")
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../daemon-go"))
            .args([
                "test",
                "-run",
                "^TestProcessIdentityOracle$",
                "-v",
                "./internal/resourcebroker",
            ])
            .env("GODDARD_BROKER_IDENTITY_PID", pid.to_string())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        let actual: u64 = stdout
            .lines()
            .find_map(|line| line.strip_prefix("BROKER_STAMP:"))
            .expect("Go process identity missing")
            .parse()
            .unwrap();
        assert_eq!(actual, expected);
    }

    #[test]
    fn go_broker_android_inventory_compatibility_fixtures() {
        #[derive(Deserialize)]
        struct Fixture {
            name: String,
            input: String,
            expected: Vec<String>,
        }
        let fixtures: Vec<Fixture> = serde_json::from_str(include_str!(
            "../../../daemon-go/internal/resourcebroker/testdata/android_processes.json"
        ))
        .unwrap();
        for fixture in fixtures {
            assert_eq!(
                android_devices(&fixture.input),
                fixture.expected,
                "{}",
                fixture.name
            );
        }
    }

    #[test]
    fn go_broker_wait_reason_compatibility_fixtures() {
        #[derive(Deserialize)]
        struct FixtureObservation {
            devices: Vec<String>,
            blind: Vec<String>,
        }
        #[derive(Deserialize)]
        struct Fixture {
            name: String,
            rows: Vec<Reservation>,
            position: usize,
            policy: ResourcePolicy,
            observation: FixtureObservation,
            external: Vec<String>,
            expected: String,
        }
        let fixtures: Vec<Fixture> = serde_json::from_str(include_str!(
            "../../../daemon-go/internal/resourcebroker/testdata/wait_reasons.json"
        ))
        .unwrap();
        for fixture in fixtures {
            let ledger = Ledger {
                reservations: fixture.rows,
            };
            let observation = Observation {
                devices: fixture.observation.devices,
                blind: fixture.observation.blind,
                errors: Vec::new(),
            };
            let actual = wait_reason(
                &ledger.reservations[fixture.position],
                fixture.position,
                &ledger,
                &fixture.policy,
                &observation,
                &fixture.external,
            );
            assert_eq!(actual, fixture.expected, "{}", fixture.name);
        }
    }

    #[test]
    #[cfg(unix)]
    fn go_broker_operations_compatibility_fixtures() {
        #[derive(Deserialize)]
        struct Fixture {
            name: String,
            kind: String,
            task: Uuid,
            id: Uuid,
            owner_pid: u32,
            row: Reservation,
            ok: bool,
            expect_owner: Option<u32>,
            cancelled: bool,
            released: bool,
            turn_id: Option<Uuid>,
            #[serde(default)]
            workload_pid: u32,
            #[serde(default)]
            holder_pid: u32,
            expect_workload: Option<u32>,
            expect_holder: u32,
        }
        let fixtures: Vec<Fixture> = serde_json::from_str(include_str!(
            "../../../daemon-go/internal/resourcebroker/testdata/operations.json"
        ))
        .unwrap();
        let pid = |value| match value {
            11 => std::process::id(),
            12 => i32::MAX as u32,
            13 => unsafe { libc::getpgrp() as u32 },
            _ => value,
        };
        for fixture in fixtures {
            let h = Harness::new();
            let mut row = fixture.row;
            row.holder_pid = pid(row.holder_pid);
            row.daemon_pid = pid(row.daemon_pid);
            row.owner_pid = row.owner_pid.map(pid);
            row.workload_pid = row.workload_pid.map(pid);
            let operation = match fixture.kind.as_str() {
                "status" => ResourceOperation::Status {
                    id: Some(fixture.id),
                },
                "lease_status" => ResourceOperation::LeaseStatus { id: fixture.id },
                "reanchor" => ResourceOperation::Reanchor {
                    id: fixture.id,
                    owner_pid: pid(fixture.owner_pid),
                },
                "release" => ResourceOperation::Release { id: fixture.id },
                "cancel" => ResourceOperation::Cancel { id: fixture.id },
                "attach" => ResourceOperation::Attach {
                    id: fixture.id,
                    workload_pid: pid(fixture.workload_pid),
                },
                "finish" => ResourceOperation::Finish {
                    id: fixture.id,
                    holder_pid: pid(fixture.holder_pid),
                },
                _ => panic!("unknown operation"),
            };
            fs::create_dir_all(&h.broker.root).unwrap();
            fs::write(
                h.broker.root.join("state.json"),
                serde_json::to_vec(&Ledger {
                    reservations: vec![row],
                })
                .unwrap(),
            )
            .unwrap();
            let result = h.broker.reconcile(
                fixture.task,
                operation,
                None,
                fixture.turn_id,
                Observation::default(),
            );
            assert_eq!(result.is_ok(), fixture.ok, "{}", fixture.name);
            if let Ok(status) = result {
                assert_eq!(status.reservations.len(), 1, "{}", fixture.name);
                let row = &status.reservations[0];
                assert_eq!(
                    row.owner_pid,
                    fixture.expect_owner.map(pid),
                    "{}",
                    fixture.name
                );
                assert_eq!(row.cancelled, fixture.cancelled, "{}", fixture.name);
                assert_eq!(row.released, fixture.released, "{}", fixture.name);
                assert_eq!(
                    row.holder_pid,
                    pid(fixture.expect_holder),
                    "{}",
                    fixture.name
                );
                assert_eq!(
                    row.workload_pid,
                    fixture.expect_workload.map(pid),
                    "{}",
                    fixture.name
                );
            }
        }
    }

    #[test]
    fn go_broker_resource_validation_compatibility_fixtures() {
        #[derive(Deserialize)]
        struct Fixture {
            name: String,
            input: ResourceSet,
            policy: ResourcePolicy,
            allow_empty: bool,
            valid: bool,
            expected: ResourceSet,
        }
        let fixtures: Vec<Fixture> = serde_json::from_str(include_str!(
            "../../../daemon-go/internal/resourcebroker/testdata/resource_validation.json"
        ))
        .unwrap();
        for mut fixture in fixtures {
            let result = if fixture.allow_empty {
                validate_set(&mut fixture.input, &fixture.policy)
            } else {
                validate(&mut fixture.input, &fixture.policy)
            };
            assert_eq!(result.is_ok(), fixture.valid, "{}", fixture.name);
            if fixture.valid {
                assert_eq!(fixture.input, fixture.expected, "{}", fixture.name);
            }
        }
    }

    #[test]
    #[cfg(unix)]
    fn go_broker_acquire_compatibility_fixtures() {
        #[derive(Deserialize)]
        struct Fixture {
            name: String,
            rows: Vec<Reservation>,
            task: Uuid,
            resources: ResourceSet,
            parent: Option<Uuid>,
            turn_id: Option<Uuid>,
            holder_pid: u32,
            wait_seconds: u32,
            purpose: String,
            ok: bool,
            expect_count: usize,
            expect_borrowed: bool,
            expect_reused: bool,
        }
        let fixtures: Vec<Fixture> = serde_json::from_str(include_str!(
            "../../../daemon-go/internal/resourcebroker/testdata/acquire.json"
        ))
        .unwrap();
        let pid = |value| match value {
            11 => std::process::id(),
            12 => i32::MAX as u32,
            22 => unsafe { libc::getppid() as u32 },
            _ => value,
        };
        for mut fixture in fixtures {
            let h = Harness::new();
            for row in &mut fixture.rows {
                row.holder_pid = pid(row.holder_pid);
                row.daemon_pid = pid(row.daemon_pid);
            }
            fs::create_dir_all(&h.broker.root).unwrap();
            fs::write(
                h.broker.root.join("state.json"),
                serde_json::to_vec(&Ledger {
                    reservations: fixture.rows,
                })
                .unwrap(),
            )
            .unwrap();
            let operation = ResourceOperation::Acquire {
                resources: fixture.resources,
                purpose: fixture.purpose,
                holder_pid: pid(fixture.holder_pid),
                wait_seconds: fixture.wait_seconds,
                parent: fixture.parent,
            };
            let result = h.broker.reconcile(
                fixture.task,
                operation,
                None,
                fixture.turn_id,
                Observation::default(),
            );
            assert_eq!(result.is_ok(), fixture.ok, "{}", fixture.name);
            if let Ok(status) = result {
                assert_eq!(
                    status.reservations.len(),
                    fixture.expect_count,
                    "{}",
                    fixture.name
                );
                assert_eq!(status.borrowed, fixture.expect_borrowed, "{}", fixture.name);
                assert_eq!(
                    status.request_id
                        == Some(Uuid::parse_str("10000000-0000-4000-8000-000000000001").unwrap()),
                    fixture.expect_reused,
                    "{}",
                    fixture.name
                );
            }
        }
    }

    #[test]
    #[cfg(unix)]
    fn go_broker_admission_compatibility_fixtures() {
        #[derive(Deserialize)]
        struct Fixture {
            name: String,
            rows: Vec<Reservation>,
            task: Uuid,
            id: Uuid,
            resources: ResourceSet,
            claim: AdmissionClaim,
            purpose: String,
            ok: bool,
            granted: bool,
            blockers: Vec<AdmissionBlocker>,
            count: usize,
        }
        let fixtures: Vec<Fixture> = serde_json::from_str(include_str!(
            "../../../daemon-go/internal/resourcebroker/testdata/admission.json"
        ))
        .unwrap();
        let pid = |value| match value {
            11 => std::process::id(),
            13 => unsafe { libc::getpgrp() as u32 },
            _ => value,
        };
        for mut fixture in fixtures {
            let h = Harness::new();
            for row in &mut fixture.rows {
                row.holder_pid = pid(row.holder_pid);
                row.daemon_pid = pid(row.daemon_pid);
                row.workload_pid = row.workload_pid.map(pid);
            }
            fs::create_dir_all(&h.broker.root).unwrap();
            fs::write(
                h.broker.root.join("state.json"),
                serde_json::to_vec(&Ledger {
                    reservations: fixture.rows,
                })
                .unwrap(),
            )
            .unwrap();
            let operation = ResourceOperation::Admission {
                id: fixture.id,
                resources: fixture.resources,
                purpose: fixture.purpose,
                claim: fixture.claim,
            };
            let result = h
                .broker
                .transaction(fixture.task, operation, Observation::default());
            assert_eq!(result.is_ok(), fixture.ok, "{}", fixture.name);
            if let Ok(status) = result {
                assert_eq!(status.reservations.len(), fixture.count, "{}", fixture.name);
                assert_eq!(
                    status
                        .reservations
                        .iter()
                        .any(|r| r.id == fixture.id && r.granted_at.is_some()),
                    fixture.granted,
                    "{}",
                    fixture.name
                );
                assert_eq!(
                    status.admission_blockers, fixture.blockers,
                    "{}",
                    fixture.name
                );
            }
        }
    }

    struct Harness {
        broker: Broker,
    }
    impl Harness {
        fn new() -> Self {
            Self {
                broker: Broker {
                    root: std::env::temp_dir()
                        .join(format!("goddard-broker-test-{}", Uuid::new_v4())),
                },
            }
        }
        fn op(&self, task: Uuid, op: ResourceOperation) -> ResourceStatus {
            self.broker
                .transaction(task, op, Observation::default())
                .unwrap()
        }
        fn acquire(&self, task: Uuid, resources: ResourceSet) -> ResourceStatus {
            self.op(task, acquisition(resources, None))
        }
        fn mutate(&self, f: impl FnOnce(&mut Ledger)) {
            let path = self.broker.root.join("state.json");
            let mut ledger: Ledger = read_json(&path).unwrap().unwrap();
            f(&mut ledger);
            fs::write(path, serde_json::to_vec(&ledger).unwrap()).unwrap();
        }
    }
    impl Drop for Harness {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.broker.root);
        }
    }
    fn acquisition(resources: ResourceSet, parent: Option<Uuid>) -> ResourceOperation {
        ResourceOperation::Acquire {
            resources,
            purpose: "simulated test".into(),
            holder_pid: std::process::id(),
            wait_seconds: 60,
            parent,
        }
    }
    fn build() -> ResourceSet {
        ResourceSet {
            native_builds: 1,
            ..Default::default()
        }
    }
    fn ios() -> ResourceSet {
        ResourceSet {
            exclusive: vec!["ios:00000000-0000-0000-0000-000000000001".into()],
            resident_devices: 1,
            ..Default::default()
        }
    }
    fn android() -> ResourceSet {
        ResourceSet {
            exclusive: vec!["android:Pixel_Test".into()],
            resident_devices: 1,
            ..Default::default()
        }
    }
    fn linux() -> ResourceSet {
        ResourceSet {
            exclusive: vec!["linux:gtk-proof-vm".into()],
            resident_devices: 1,
            native_builds: 1,
            ..Default::default()
        }
    }
    fn id(s: &ResourceStatus) -> Uuid {
        s.request_id.unwrap()
    }
    fn granted(s: &ResourceStatus, id: Uuid) -> bool {
        s.reservations
            .iter()
            .any(|r| r.id == id && r.granted_at.is_some())
    }
    struct Workload(Child);
    impl Workload {
        #[cfg(unix)]
        fn start() -> Self {
            use std::os::unix::process::CommandExt;
            Self(
                Command::new("/bin/sleep")
                    .arg("30")
                    .process_group(0)
                    .spawn()
                    .unwrap(),
            )
        }
        fn stop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    impl Drop for Workload {
        fn drop(&mut self) {
            self.stop();
        }
    }

    // operate() is the supervised-workload entry point and is Unix-only.
    #[cfg(unix)]
    #[test]
    fn operate_probes_devices_only_for_status_and_device_claims() {
        let h = Harness::new();
        let task = Uuid::new_v4();
        // Device-free acquire, release, and cancel never spawn xcrun+ps —
        // they report "not probed" instead of a live inventory.
        let status = h.broker.operate(task, acquisition(build(), None)).unwrap();
        assert_eq!(status.observation_errors, ["device inventory not probed"]);
        let lease = ResourceOperation::LeaseStatus { id: id(&status) };
        let supervised = h.broker.operate(task, lease.clone()).unwrap();
        assert!(supervised.lease_status_supported);
        assert!(granted(&supervised, id(&status)));
        assert_eq!(supervised.observation_errors, ["device inventory not probed"]);
        assert!(h.broker.operate(Uuid::new_v4(), lease).is_err());
        let status = h
            .broker
            .operate(task, ResourceOperation::Release { id: id(&status) })
            .unwrap();
        assert_eq!(status.observation_errors, ["device inventory not probed"]);
        // Status still runs the real (cached) observation — its errors are
        // genuine probe failures, never the skip marker.
        let status = h
            .broker
            .operate(task, ResourceOperation::Status { id: None })
            .unwrap();
        assert!(
            !status
                .observation_errors
                .iter()
                .any(|error| error == "device inventory not probed")
        );
    }

    #[cfg(unix)]
    #[test]
    fn fresh_inventory_leaves_authority_open_and_retries_after_device_ownership_changes() {
        let h = Harness::new();
        let owner = Uuid::new_v4();
        let device = id(&h.acquire(owner, ios()));
        let build_task = Uuid::new_v4();
        let build_id = id(&h.acquire(build_task, build()));
        let waiter = Uuid::new_v4();
        let (entered, entered_rx) = std::sync::mpsc::channel();
        let (resume, resume_rx) = std::sync::mpsc::channel();
        let (completed, completed_rx) = std::sync::mpsc::channel();

        std::thread::scope(|scope| {
            let broker = &h.broker;
            let probe = scope.spawn(move || {
                let mut calls = 0;
                let status = broker
                    .with_fresh_inventory(waiter, acquisition(ios(), None), None, || {
                        calls += 1;
                        if calls == 1 {
                            entered.send(()).unwrap();
                            resume_rx.recv_timeout(Duration::from_secs(3)).unwrap();
                            // This sample predates cancellation and must not
                            // retire the device that the next sample sees.
                            Observation::default()
                        } else {
                            Observation {
                                devices: ios().exclusive,
                                ..Observation::default()
                            }
                        }
                    })
                    .unwrap();
                (status, calls)
            });
            entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            let control = scope.spawn(move || {
                let lease = broker
                    .operate(build_task, ResourceOperation::LeaseStatus { id: build_id })
                    .unwrap();
                let cancelled = broker
                    .operate(owner, ResourceOperation::Cancel { id: device })
                    .unwrap();
                completed.send((lease, cancelled)).unwrap();
            });
            let controls = completed_rx.recv_timeout(Duration::from_secs(2));
            resume.send(()).unwrap();
            let (lease, cancelled) = controls.expect("control requests waited for inventory");
            assert!(granted(&lease, build_id));
            assert!(
                cancelled
                    .reservations
                    .iter()
                    .any(|r| r.id == device && r.cancelled)
            );
            control.join().unwrap();
            let (status, calls) = probe.join().unwrap();
            assert_eq!(calls, 2);
            assert!(!granted(&status, id(&status)));
            assert!(status.reservations.iter().any(|r| r.id == device));
        });
    }

    #[test]
    fn status_refreshes_diagnostics_without_writing_and_persists_grants() {
        let h = Harness::new();
        let task = Uuid::new_v4();
        let resources = ios();
        let external = Observation {
            devices: resources.exclusive.clone(),
            ..Default::default()
        };
        let pending = h
            .broker
            .transaction(task, acquisition(resources, None), external.clone())
            .unwrap();
        let id = id(&pending);
        assert!(!granted(&pending, id));

        let path = h.broker.root.join("state.json");
        h.mutate(|ledger| {
            ledger.reservations[0].duration_seconds = u64::MAX;
            ledger.reservations[0].waiting_on = None;
        });
        let unchanged = fs::read(&path).unwrap();
        let status = h
            .broker
            .transaction(task, ResourceOperation::Status { id: Some(id) }, external)
            .unwrap();
        assert!(!granted(&status, id));
        assert_ne!(status.reservations[0].duration_seconds, u64::MAX);
        assert!(status.reservations[0].waiting_on.is_some());
        assert_eq!(fs::read(&path).unwrap(), unchanged);

        let status = h.op(task, ResourceOperation::Status { id: Some(id) });
        assert!(granted(&status, id));
        let persisted: Ledger = read_json(&path).unwrap().unwrap();
        assert_eq!(persisted.reservations, status.reservations);
    }

    #[test]
    fn failed_inventory_retains_only_its_own_device_class() {
        for (stopped, unknown, blind) in
            [(ios(), android(), "android:"), (android(), ios(), "ios:")]
        {
            let h = Harness::new();
            h.broker
                .set_policy(&ResourcePolicy {
                    resident_devices: 2,
                    ..Default::default()
                })
                .unwrap();
            let a = Uuid::new_v4();
            let b = Uuid::new_v4();
            let stopped_id = id(&h.acquire(a, stopped.clone()));
            let unknown_id = id(&h.acquire(b, unknown));
            for (owner, id) in [(a, stopped_id), (b, unknown_id)] {
                h.broker
                    .transaction(
                        owner,
                        ResourceOperation::Release { id },
                        Observation::unprobed(),
                    )
                    .unwrap();
            }
            let observation = || Observation {
                devices: vec![],
                blind: vec![blind.into()],
                errors: vec!["one device inventory unavailable".into()],
            };
            let next = h
                .broker
                .transaction(Uuid::new_v4(), acquisition(stopped, None), observation())
                .unwrap();
            assert!(granted(&next, id(&next)));
            assert!(next.reservations.iter().all(|r| r.id != stopped_id));
            assert!(next.reservations.iter().any(|r| r.id == unknown_id));

            // A later successful inventory also releases the unknown claim.
            let recovered = h.op(a, ResourceOperation::Status { id: None });
            assert!(recovered.reservations.iter().all(|r| r.id != unknown_id));
        }
    }

    #[test]
    fn unprobed_admissions_preserve_device_ownership_and_waiters() {
        for resources in [ResourceSet::default(), build()] {
            let h = Harness::new();
            h.broker
                .set_policy(&ResourcePolicy {
                    resident_devices: 2,
                    ..Default::default()
                })
                .unwrap();
            let owner = Uuid::new_v4();
            let retained = id(&h.acquire(owner, ios()));
            h.broker.release_admission(owner, retained);
            let waiter = Uuid::new_v4();
            let queued = h
                .broker
                .transaction(
                    waiter,
                    acquisition(android(), None),
                    Observation {
                        devices: [ios().exclusive, android().exclusive].concat(),
                        ..Default::default()
                    },
                )
                .unwrap();
            let queued_id = id(&queued);
            assert!(!granted(&queued, queued_id));
            let admission = h
                .broker
                .try_admission(
                    Uuid::new_v4(),
                    Uuid::new_v4(),
                    resources,
                    "device-free admission".into(),
                    AdmissionClaim {
                        daemon: Uuid::new_v4(),
                        provider: "codex".into(),
                        model: "test".into(),
                        live_limit: 1,
                        hard_cap: 1,
                        allow_burst: false,
                        skip_wait_order: false,
                    },
                )
                .unwrap();
            assert!(admission.granted);
            assert!(
                admission
                    .status
                    .reservations
                    .iter()
                    .any(|r| r.id == retained)
            );
            assert!(!granted(&admission.status, queued_id));

            // Only an actual observation that both devices stopped can
            // release the retained device and grant the parked request.
            let stopped = h.op(waiter, ResourceOperation::Status { id: None });
            assert!(stopped.reservations.iter().all(|r| r.id != retained));
            assert!(granted(&stopped, queued_id));
        }
    }

    #[test]
    fn cancelled_device_claim_does_not_block_its_tasks_next_build() {
        let h = Harness::new();
        let task = Uuid::new_v4();
        let first = id(&h.acquire(
            task,
            ResourceSet {
                native_builds: 1,
                ..ios()
            },
        ));
        h.mutate(|ledger| ledger.reservations[0].holder_pid = i32::MAX as u32);
        let observation = || Observation {
            devices: ios().exclusive,
            ..Default::default()
        };
        let next = h
            .broker
            .transaction(task, acquisition(build(), None), observation())
            .unwrap();
        assert!(granted(&next, id(&next)));
        let retained = next.reservations.iter().find(|r| r.id == first).unwrap();
        assert!(retained.cancelled);
        assert_eq!(retained.resources, ios());

        // The old device still consumes capacity, even though it no
        // longer prevents this task from acquiring unrelated resources.
        let device = h
            .broker
            .transaction(Uuid::new_v4(), acquisition(ios(), None), observation())
            .unwrap();
        assert!(!granted(&device, id(&device)));
    }

    #[test]
    fn admission_uses_spare_capacity_without_starving_a_device_waiter() {
        let h = Harness::new();
        h.broker
            .set_policy(&ResourcePolicy {
                native_builds: 3,
                ..Default::default()
            })
            .unwrap();
        let waiter = Uuid::new_v4();
        let head = h
            .broker
            .transaction(
                waiter,
                acquisition(
                    ResourceSet {
                        native_builds: 1,
                        ..ios()
                    },
                    None,
                ),
                Observation {
                    devices: ios().exclusive,
                    ..Default::default()
                },
            )
            .unwrap();
        let head_id = id(&head);
        assert!(!granted(&head, head_id));
        let claim = || AdmissionClaim {
            daemon: Uuid::new_v4(),
            provider: "codex".into(),
            model: "test".into(),
            live_limit: 1,
            hard_cap: 1,
            allow_burst: false,
            skip_wait_order: false,
        };
        let spare = h
            .broker
            .try_admission(
                Uuid::new_v4(),
                Uuid::new_v4(),
                ResourceSet {
                    native_builds: 2,
                    ..Default::default()
                },
                "use spare builds".into(),
                claim(),
            )
            .unwrap();
        assert!(spare.granted);
        assert!(!granted(&spare.status, head_id));
        let last_slot = h
            .broker
            .try_admission(
                Uuid::new_v4(),
                Uuid::new_v4(),
                build(),
                "must leave capacity for the head".into(),
                claim(),
            )
            .unwrap();
        assert!(!last_slot.granted);
        assert!(last_slot.blockers.iter().any(|blocker| matches!(
            blocker,
            AdmissionBlocker::HostResources { detail } if detail.contains("earlier resource request")
        )));
        assert!(granted(
            &h.op(waiter, ResourceOperation::Status { id: None }),
            head_id,
        ));
    }

    #[test]
    fn independent_project_daemons_share_one_atomic_fifo_authority() {
        let h = Harness::new();
        let barrier = Arc::new(Barrier::new(9));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let root = h.broker.root.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    // Separate broker instances model daemons belonging to unrelated projects/worktrees.
                    barrier.wait();
                    Broker { root }
                        .transaction(
                            Uuid::new_v4(),
                            acquisition(build(), None),
                            Observation::default(),
                        )
                        .unwrap()
                })
            })
            .collect();
        barrier.wait();
        for thread in threads {
            thread.join().unwrap();
        }
        let status = h.op(Uuid::new_v4(), ResourceOperation::Status { id: None });
        assert_eq!(status.reservations.len(), 8);
        assert_eq!(
            status
                .reservations
                .iter()
                .filter(|r| r.granted_at.is_some())
                .count(),
            1
        );
        let first = &status.reservations[0];
        assert!(first.granted_at.is_some());
        h.op(first.task, ResourceOperation::Release { id: first.id });
        let after = h.op(Uuid::new_v4(), ResourceOperation::Status { id: None });
        assert_eq!(after.reservations[0].id, status.reservations[1].id);
        assert!(after.reservations[0].granted_at.is_some());
    }

    #[test]
    fn atomic_sets_do_not_hold_partial_resources_and_fifo_prevents_starvation() {
        let h = Harness::new();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let c = Uuid::new_v4();
        let first = h.acquire(a, build());
        let second = h.acquire(
            b,
            ResourceSet {
                native_builds: 1,
                desktop_input: 1,
                ..Default::default()
            },
        );
        let third = h.acquire(
            c,
            ResourceSet {
                desktop_input: 1,
                ..Default::default()
            },
        );
        assert!(!granted(&second, id(&second)));
        assert!(!granted(&third, id(&third)));
        h.op(a, ResourceOperation::Release { id: id(&first) });
        let status = h.op(
            b,
            ResourceOperation::Status {
                id: Some(id(&second)),
            },
        );
        assert!(granted(&status, id(&second)));
        assert!(!granted(&status, id(&third)));
    }

    #[test]
    fn blocked_device_waiter_leaves_spare_build_capacity_without_losing_fifo_priority() {
        let h = Harness::new();
        h.op(Uuid::new_v4(), ResourceOperation::Status { id: None });
        fs::write(
            h.broker.root.join("policy.json"),
            serde_json::to_vec(&ResourcePolicy {
                native_builds: 3,
                ..Default::default()
            })
            .unwrap(),
        )
        .unwrap();
        let device_task = Uuid::new_v4();
        let observation = || Observation {
            devices: ios().exclusive,
            blind: vec![],
            errors: vec![],
        };
        let device = h
            .broker
            .transaction(
                device_task,
                acquisition(
                    ResourceSet {
                        native_builds: 1,
                        ..ios()
                    },
                    None,
                ),
                observation(),
            )
            .unwrap();
        assert!(!granted(&device, id(&device)));
        let build_task = Uuid::new_v4();
        let native = h
            .broker
            .transaction(
                build_task,
                acquisition(
                    ResourceSet {
                        native_builds: 2,
                        ..Default::default()
                    },
                    None,
                ),
                observation(),
            )
            .unwrap();
        assert!(granted(&native, id(&native)));
        assert!(!granted(&native, id(&device)));
        let later_task = Uuid::new_v4();
        let later = h
            .broker
            .transaction(later_task, acquisition(build(), None), observation())
            .unwrap();
        // The last slot remains available for the earlier atomic request.
        assert!(!granted(&later, id(&later)));
        let status = h.op(device_task, ResourceOperation::Status { id: None });
        assert!(granted(&status, id(&device)));
        assert!(!granted(&status, id(&later)));
        h.op(build_task, ResourceOperation::Release { id: id(&native) });
        let status = h.op(later_task, ResourceOperation::Status { id: None });
        assert!(granted(&status, id(&later)));
    }

    #[test]
    fn device_blocked_head_yields_the_device_slot_and_names_its_wait() {
        let h = Harness::new();
        h.op(Uuid::new_v4(), ResourceOperation::Status { id: None });
        fs::write(
            h.broker.root.join("policy.json"),
            serde_json::to_vec(&ResourcePolicy {
                resident_devices: 1,
                ..Default::default()
            })
            .unwrap(),
        )
        .unwrap();
        let taken_device = "ios:00000000-0000-0000-0000-000000000042".to_string();
        let observation = || Observation {
            devices: vec![taken_device.clone()],
            blind: vec![],
            errors: vec![],
        };
        let head_task = Uuid::new_v4();
        // The head parks on a device running outside the ledger — it
        // cannot grant this pass no matter what capacity is free.
        let head = h
            .broker
            .transaction(
                head_task,
                acquisition(
                    ResourceSet {
                        exclusive: vec![taken_device.clone()],
                        resident_devices: 1,
                        ..Default::default()
                    },
                    None,
                ),
                observation(),
            )
            .unwrap();
        assert!(!granted(&head, id(&head)));
        // A satisfiable request for a different device bypasses it —
        // before the fix the head's resident-device claim starved it.
        let behind = h
            .broker
            .transaction(
                Uuid::new_v4(),
                acquisition(
                    ResourceSet {
                        exclusive: vec!["ios:00000000-0000-0000-0000-000000000099".into()],
                        resident_devices: 1,
                        ..Default::default()
                    },
                    None,
                ),
                observation(),
            )
            .unwrap();
        assert!(granted(&behind, id(&behind)));
        let status = h
            .broker
            .transaction(
                head_task,
                ResourceOperation::Status { id: None },
                observation(),
            )
            .unwrap();
        let head = status
            .reservations
            .iter()
            .find(|r| r.id == id(&head))
            .unwrap();
        assert_eq!(
            head.waiting_on.as_deref(),
            Some(format!("device {taken_device} is running outside Goddard").as_str())
        );
    }

    #[test]
    fn cancellation_timeout_and_dead_queue_holders_let_next_request_progress() {
        let h = Harness::new();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let c = Uuid::new_v4();
        let first = h.acquire(a, build());
        let second = h.acquire(b, build());
        let third = h.acquire(c, build());
        assert!(
            h.broker
                .transaction(
                    a,
                    ResourceOperation::Cancel { id: id(&second) },
                    Observation::default()
                )
                .is_err()
        );
        h.op(b, ResourceOperation::Cancel { id: id(&second) });
        h.mutate(|ledger| {
            ledger
                .reservations
                .iter_mut()
                .find(|r| r.id == id(&third))
                .unwrap()
                .deadline = 0
        });
        let status = h.op(a, ResourceOperation::Status { id: None });
        assert_eq!(status.reservations.len(), 1);
        assert_eq!(status.reservations[0].id, id(&first));
        let fourth = h.acquire(b, build());
        h.mutate(|ledger| {
            ledger
                .reservations
                .iter_mut()
                .find(|r| r.id == id(&fourth))
                .unwrap()
                .holder_pid = u32::MAX / 2
        });
        assert_eq!(
            h.op(a, ResourceOperation::Status { id: None })
                .reservations
                .len(),
            1
        );
    }

    #[test]
    #[cfg(unix)]
    fn owner_death_or_expired_deadline_never_reassigns_live_workload() {
        let h = Harness::new();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let first = h.acquire(a, build());
        let mut workload = Workload::start();
        h.op(
            a,
            ResourceOperation::Attach {
                id: id(&first),
                workload_pid: workload.0.id(),
            },
        );
        h.mutate(|ledger| {
            let r = &mut ledger.reservations[0];
            r.holder_pid = u32::MAX / 2;
            r.daemon_pid = u32::MAX / 2;
            r.deadline = 0;
        });
        // A brand-new broker instance models crash/restart recovery from disk.
        let second = Broker {
            root: h.broker.root.clone(),
        }
        .transaction(b, acquisition(build(), None), Observation::default())
        .unwrap();
        assert!(!granted(&second, id(&second)));
        assert!(second.reservations[0].cancelled);
        workload.stop();
        let status = h.op(b, ResourceOperation::Status { id: None });
        assert!(granted(&status, id(&second)));
    }

    #[test]
    #[cfg(unix)]
    fn release_keeps_capacity_until_registered_process_group_exits() {
        let h = Harness::new();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let first = h.acquire(a, build());
        let mut workload = Workload::start();
        h.op(
            a,
            ResourceOperation::Attach {
                id: id(&first),
                workload_pid: workload.0.id(),
            },
        );
        h.op(a, ResourceOperation::Release { id: id(&first) });
        let second = h.acquire(b, build());
        assert!(!granted(&second, id(&second)));
        // A live holder owns its group: release never signals it.
        let retained = second
            .reservations
            .iter()
            .find(|r| r.id == id(&first))
            .unwrap();
        assert!(retained.reap_signalled_at.is_none());
        assert!(workload.0.try_wait().unwrap().is_none());
        workload.stop();
        assert!(granted(
            &h.op(b, ResourceOperation::Status { id: None }),
            id(&second)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn clear_lock_fences_workload_identity_and_preserves_queue_handoff() {
        let h = Harness::new();
        let owner = Uuid::new_v4();
        let waiter = Uuid::new_v4();
        let first = id(&h.acquire(owner, build()));
        let mut workload = Workload::start();
        let attached = h.op(
            owner,
            ResourceOperation::Attach {
                id: first,
                workload_pid: workload.0.id(),
            },
        );
        let stamp = attached
            .reservations
            .iter()
            .find(|row| row.id == first)
            .unwrap()
            .workload_started
            .expect("workload identity");
        let second = id(&h.acquire(waiter, build()));
        let clear = || {
            h.broker.reconcile(
                Uuid::nil(),
                ResourceOperation::Status { id: None },
                Some(first),
                None,
                Observation::default(),
            )
        };

        h.mutate(|ledger| ledger.reservations[0].workload_started = Some(stamp.wrapping_add(1)));
        assert!(clear().is_err());
        assert!(workload.0.try_wait().unwrap().is_none());

        h.mutate(|ledger| ledger.reservations[0].workload_started = Some(stamp));
        let stopping = clear().unwrap();
        assert!(!granted(&stopping, second));
        assert!(
            stopping
                .reservations
                .iter()
                .any(|row| row.id == first && row.cancelled)
        );
        assert!(workload.0.try_wait().unwrap().is_none());
        workload.stop();
        assert!(granted(&clear().unwrap(), second));
    }

    #[test]
    fn cross_platform_resident_capacity_counts_retained_idle_but_not_user_owned_devices() {
        let h = Harness::new();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let first = h.acquire(a, ios());
        let observed = || Observation {
            devices: ios().exclusive,
            blind: vec![],
            errors: vec![],
        };
        h.broker
            .transaction(a, ResourceOperation::Release { id: id(&first) }, observed())
            .unwrap();
        let second = h
            .broker
            .transaction(b, acquisition(android(), None), observed())
            .unwrap();
        assert!(!granted(&second, id(&second)));
        assert!(second.external_devices.is_empty());
        let status = h.op(b, ResourceOperation::Status { id: None }); // device has shut down
        assert!(granted(&status, id(&second)));
        let external_host = Harness::new();
        let user_device = external_host
            .broker
            .transaction(a, acquisition(android(), None), observed())
            .unwrap();
        assert!(granted(&user_device, id(&user_device)));
        assert_eq!(user_device.external_devices, ios().exclusive);
        // The unrelated Android claim is admitted despite the external iOS
        // device. Native builds remain an independent pool.
        let native = external_host
            .broker
            .transaction(b, acquisition(build(), None), observed())
            .unwrap();
        assert!(granted(&native, id(&native)));

        let same_device_host = Harness::new();
        let same_device = same_device_host
            .broker
            .transaction(a, acquisition(ios(), None), observed())
            .unwrap();
        assert!(!granted(&same_device, id(&same_device)));
    }

    /// A brokered Linux VM is a named resident device: it validates like
    /// ios:/android:, draws on the same shared resident pool, and keeps
    /// its exclusive-key ownership.
    #[test]
    fn linux_vm_reservations_share_the_resident_pool_and_exclusive_ownership() {
        let h = Harness::new();
        h.op(Uuid::new_v4(), ResourceOperation::Status { id: None });
        fs::write(
            h.broker.root.join("policy.json"),
            serde_json::to_vec(&ResourcePolicy {
                resident_devices: 2,
                ..Default::default()
            })
            .unwrap(),
        )
        .unwrap();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let c = Uuid::new_v4();
        // The exact GTK-proof set: named VM, one resident slot, one build.
        let first = h.acquire(a, linux());
        assert!(granted(&first, id(&first)));
        // A differently named VM takes the second resident slot; the same
        // name is exclusive even with spare resident capacity.
        let other_vm = h.acquire(
            b,
            ResourceSet {
                exclusive: vec!["linux:other-vm".into()],
                resident_devices: 1,
                ..Default::default()
            },
        );
        assert!(granted(&other_vm, id(&other_vm)));
        let same_vm = h.acquire(c, linux());
        assert!(!granted(&same_vm, id(&same_vm)));
        // Ownership: another task cannot release or even poll a foreign id.
        assert!(
            h.broker
                .transaction(
                    c,
                    ResourceOperation::Release { id: id(&first) },
                    Observation::default()
                )
                .is_err()
        );
        h.op(a, ResourceOperation::Release { id: id(&first) });
        let status = h.op(c, ResourceOperation::Status { id: None });
        assert!(granted(&status, id(&same_vm)));
    }

    /// The resident slot is global: a held Linux VM leaves no room for a
    /// mobile resident claim, and vice versa.
    #[test]
    fn linux_vm_residency_contends_with_mobile_devices_on_one_pool() {
        let h = Harness::new();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let vm = h.acquire(a, linux());
        assert!(granted(&vm, id(&vm)));
        let mobile = h.acquire(b, ios());
        assert!(!granted(&mobile, id(&mobile)));
        h.op(a, ResourceOperation::Release { id: id(&vm) });
        let status = h.op(b, ResourceOperation::Status { id: None });
        assert!(granted(&status, id(&mobile)));
    }

    /// With no inventory probe a `linux:` claim lives and dies with its
    /// reservation: release frees it even while mobile inventory probes
    /// are failing, while an observed `linux:` key retains and excludes
    /// exactly like a mobile device.
    #[test]
    fn linux_vm_residency_ends_with_the_reservation_unless_observed() {
        let probe_failed = || Observation {
            devices: vec![],
            blind: vec!["ios:".into(), "android:".into()],
            errors: vec!["probe failed".into()],
        };
        // Mobile claims stay conservatively retained across a probe
        // failure; an unprobed Linux VM cannot outlive its reservation.
        let mobile_host = Harness::new();
        let a = Uuid::new_v4();
        let first = mobile_host.acquire(a, ios());
        mobile_host
            .broker
            .transaction(
                a,
                ResourceOperation::Release { id: id(&first) },
                probe_failed(),
            )
            .unwrap();
        let next = mobile_host
            .broker
            .transaction(Uuid::new_v4(), acquisition(ios(), None), probe_failed())
            .unwrap();
        assert!(!granted(&next, id(&next)));

        let linux_host = Harness::new();
        let first = linux_host.acquire(a, linux());
        linux_host
            .broker
            .transaction(
                a,
                ResourceOperation::Release { id: id(&first) },
                probe_failed(),
            )
            .unwrap();
        let next = linux_host
            .broker
            .transaction(Uuid::new_v4(), acquisition(linux(), None), probe_failed())
            .unwrap();
        assert!(granted(&next, id(&next)));

        // An observation that does report the VM retains its residency and
        // its name exactly like a still-running mobile device.
        let observed_host = Harness::new();
        let vm_running = || Observation {
            devices: vec!["linux:gtk-proof-vm".into()],
            blind: vec![],
            errors: vec![],
        };
        let first = observed_host.acquire(a, linux());
        observed_host
            .broker
            .transaction(
                a,
                ResourceOperation::Release { id: id(&first) },
                vm_running(),
            )
            .unwrap();
        let same_vm = observed_host
            .broker
            .transaction(Uuid::new_v4(), acquisition(linux(), None), vm_running())
            .unwrap();
        assert!(!granted(&same_vm, id(&same_vm)));
        let status = observed_host.op(a, ResourceOperation::Status { id: None });
        assert!(granted(&status, id(&same_vm)));

        // A VM reported running outside the ledger blocks its own name.
        let external_host = Harness::new();
        let external = external_host
            .broker
            .transaction(Uuid::new_v4(), acquisition(linux(), None), vm_running())
            .unwrap();
        assert!(!granted(&external, id(&external)));
        assert_eq!(external.external_devices, ["linux:gtk-proof-vm"]);
    }

    /// A registered process group keeps a released Linux VM claim until
    /// it exits — the same lifecycle gate mobile workloads get.
    #[test]
    #[cfg(unix)]
    fn linux_vm_release_keeps_capacity_until_registered_process_group_exits() {
        let h = Harness::new();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let first = h.acquire(a, linux());
        let mut workload = Workload::start();
        h.op(
            a,
            ResourceOperation::Attach {
                id: id(&first),
                workload_pid: workload.0.id(),
            },
        );
        h.op(a, ResourceOperation::Release { id: id(&first) });
        let second = h.acquire(b, linux());
        assert!(!granted(&second, id(&second)));
        workload.stop();
        assert!(granted(
            &h.op(b, ResourceOperation::Status { id: None }),
            id(&second)
        ));
    }

    #[test]
    fn linux_vm_names_validate_like_mobile_devices() {
        let h = Harness::new();
        for resources in [
            // Bare prefix names no VM.
            ResourceSet {
                exclusive: vec!["linux:".into()],
                resident_devices: 1,
                ..Default::default()
            },
            // A resident key still needs its resident_devices count.
            ResourceSet {
                exclusive: vec!["linux:gtk-proof-vm".into()],
                ..Default::default()
            },
            // The count must come from named resident devices.
            ResourceSet {
                resident_devices: 1,
                ..Default::default()
            },
            // The shared pool cap applies to Linux VMs too.
            ResourceSet {
                exclusive: vec!["linux:gtk-proof-vm".into(), "linux:other-vm".into()],
                resident_devices: 2,
                ..Default::default()
            },
        ] {
            assert!(
                h.broker
                    .transaction(
                        Uuid::new_v4(),
                        acquisition(resources, None),
                        Observation::default()
                    )
                    .is_err()
            );
        }
        // The exact rejected GTK-proof set is now a valid acquisition.
        let status = h.acquire(Uuid::new_v4(), linux());
        assert!(granted(&status, id(&status)));
    }

    #[test]
    fn nested_subset_borrows_without_releasing_parent_and_expansion_is_rejected() {
        let h = Harness::new();
        let task = Uuid::new_v4();
        let first = h.acquire(
            task,
            ResourceSet {
                native_builds: 1,
                desktop_input: 1,
                ..Default::default()
            },
        );
        let borrowed = h.op(task, acquisition(build(), Some(id(&first))));
        assert_eq!(id(&first), id(&borrowed));
        assert!(borrowed.borrowed);
        assert_eq!(borrowed.reservations.len(), 1);
        assert!(
            h.broker
                .transaction(
                    task,
                    acquisition(ios(), Some(id(&first))),
                    Observation::default()
                )
                .is_err()
        );
        assert!(
            h.broker
                .transaction(
                    Uuid::new_v4(),
                    acquisition(build(), Some(id(&first))),
                    Observation::default()
                )
                .is_err()
        );
        assert!(
            h.broker
                .transaction(task, acquisition(build(), None), Observation::default())
                .is_err()
        );
    }

    /// An employee admitted with an empty declared set holds only a model
    /// claim: the ticket id its session inherits is not a resource parent,
    /// so first-use `resource` calls acquire their own set top-level
    /// instead of borrowing a subset that does not exist.
    #[test]
    fn model_only_admission_passes_inherited_acquires_through_to_top_level() {
        let h = Harness::new();
        let task = Uuid::new_v4();
        let claim = || AdmissionClaim {
            daemon: Uuid::new_v4(),
            provider: "codex".into(),
            model: "gpt-5.5".into(),
            live_limit: u32::MAX,
            hard_cap: u32::MAX,
            allow_burst: false,
            skip_wait_order: false,
        };
        let ticket = h
            .broker
            .try_admission(
                task,
                Uuid::new_v4(),
                ResourceSet::default(),
                "ticket".into(),
                claim(),
            )
            .unwrap();
        assert!(ticket.granted);
        let ticket_id = ticket
            .status
            .reservations
            .iter()
            .find(|r| r.granted_at.is_some())
            .unwrap()
            .id;

        // The inherited ticket id passes through to a real acquisition.
        let first = h.op(task, acquisition(build(), Some(ticket_id)));
        let first_id = id(&first);
        assert_ne!(first_id, ticket_id);
        assert!(!first.borrowed);
        assert!(granted(&first, first_id));

        // Runs nested under the real reservation still borrow its subset,
        // and a second top-level set still cannot expand mid-hold.
        let nested = h.op(task, acquisition(build(), Some(first_id)));
        assert!(nested.borrowed);
        assert_eq!(id(&nested), first_id);
        assert!(
            h.broker
                .transaction(
                    task,
                    acquisition(
                        ResourceSet {
                            desktop_input: 1,
                            ..Default::default()
                        },
                        Some(ticket_id),
                    ),
                    Observation::default()
                )
                .is_err()
        );

        // An empty ticket also does not block a plain top-level acquire.
        let other = Uuid::new_v4();
        h.broker
            .try_admission(
                other,
                Uuid::new_v4(),
                ResourceSet::default(),
                "ticket".into(),
                claim(),
            )
            .unwrap();
        let direct = h.op(
            other,
            acquisition(
                ResourceSet {
                    desktop_input: 1,
                    ..Default::default()
                },
                None,
            ),
        );
        assert!(granted(&direct, id(&direct)));
    }

    /// A re-admission under a fresh id is the daemon's swap: the
    /// requesting task's own held claims — model slot and host set —
    /// stay out of the count, while every other task still sees the
    /// full pool.
    #[test]
    fn a_readmission_ignores_the_requesting_tasks_own_claims() {
        let h = Harness::new();
        let claim = || AdmissionClaim {
            daemon: Uuid::new_v4(),
            provider: "codex".into(),
            model: "gpt-5.5".into(),
            live_limit: 1,
            hard_cap: 1,
            allow_burst: false,
            skip_wait_order: false,
        };
        let task = Uuid::new_v4();
        let first = h
            .broker
            .try_admission(task, Uuid::new_v4(), build(), "first".into(), claim())
            .unwrap();
        assert!(first.granted);

        // Same task, fresh id, same claim + set: without the self
        // exclusion both the model lane (1/1) and the build pool (1/1)
        // would report full forever.
        let swap_id = Uuid::new_v4();
        let swap = h
            .broker
            .try_admission(task, swap_id, build(), "swap".into(), claim())
            .unwrap();
        assert!(
            swap.granted,
            "the swap re-admission blocked on its own claims: {:?}",
            swap.blockers
        );

        // Another task sees the pool as full as it is: both of the first
        // task's reservations count against it until one releases.
        let other = h
            .broker
            .try_admission(
                Uuid::new_v4(),
                Uuid::new_v4(),
                build(),
                "other".into(),
                claim(),
            )
            .unwrap();
        assert!(!other.granted);
        h.broker.release_admission(task, swap_id);
    }

    /// A force-start claim leapfrogs a parked waiter's fairness hold —
    /// the waiter loses only its place in line, never a resource it
    /// holds — while an ordinary admission still honors the FIFO shield.
    #[test]
    fn skip_wait_order_admission_leapfrogs_a_parked_waiter() {
        let h = Harness::new();
        // Desktop input is held elsewhere, so a wider request parks with
        // a claim on the still-free build pool.
        let held = h.acquire(
            Uuid::new_v4(),
            ResourceSet {
                desktop_input: 1,
                ..Default::default()
            },
        );
        assert!(granted(&held, id(&held)));
        let waiter = h.acquire(
            Uuid::new_v4(),
            ResourceSet {
                native_builds: 1,
                desktop_input: 1,
                ..Default::default()
            },
        );
        let waiter_id = id(&waiter);
        assert!(!granted(&waiter, waiter_id));

        let claim = |skip_wait_order| AdmissionClaim {
            daemon: Uuid::new_v4(),
            provider: "codex".into(),
            model: "gpt-5.5".into(),
            live_limit: u32::MAX,
            hard_cap: u32::MAX,
            allow_burst: false,
            skip_wait_order,
        };
        // An ordinary admission honors the waiter's place in line.
        let queued = h
            .broker
            .try_admission(
                Uuid::new_v4(),
                Uuid::new_v4(),
                build(),
                "queued".into(),
                claim(false),
            )
            .unwrap();
        assert!(!queued.granted);
        assert!(
            queued.blockers.iter().any(|blocker| matches!(
                blocker,
                AdmissionBlocker::HostResources { detail }
                    if detail.contains("earlier resource request")
            )),
            "expected the FIFO shield as the reason: {:?}",
            queued.blockers
        );
        // The force claim takes the free build slot over the waiter's
        // order; the waiter stays parked, its held set untouched.
        let forced = h
            .broker
            .try_admission(
                Uuid::new_v4(),
                Uuid::new_v4(),
                build(),
                "forced".into(),
                claim(true),
            )
            .unwrap();
        assert!(
            forced.granted,
            "a force claim leapfrogs the waiter: {:?}",
            forced.blockers
        );
        let status = h.op(Uuid::new_v4(), ResourceOperation::Status { id: None });
        let parked = status
            .reservations
            .iter()
            .find(|r| r.id == waiter_id)
            .unwrap();
        assert!(parked.granted_at.is_none() && !parked.released);
    }

    #[test]
    fn admission_state_ignores_unknown_claim_fields() {
        let h = Harness::new();
        let task = Uuid::new_v4();
        let reservation = Uuid::new_v4();
        let claim = AdmissionClaim {
            daemon: Uuid::new_v4(),
            provider: "codex".into(),
            model: "gpt-5.5".into(),
            live_limit: 2,
            hard_cap: 2,
            allow_burst: false,
            skip_wait_order: false,
        };
        let admitted = h
            .broker
            .try_admission(task, reservation, build(), "test".into(), claim)
            .unwrap();
        assert!(admitted.granted);

        let path = h.broker.root.join("state.json");
        let mut state: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        state["reservations"][0]["admission"]["newer_admission_field"] =
            serde_json::json!("ignored by older daemons");
        fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();

        let loaded = h
            .broker
            .transaction(
                task,
                ResourceOperation::Status { id: None },
                Observation::default(),
            )
            .unwrap();
        let loaded_claim = loaded.reservations[0].admission.as_ref().unwrap();
        assert_eq!(loaded_claim.provider, "codex");
        assert!(!loaded_claim.skip_wait_order);
    }

    #[test]
    fn invalid_policy_or_ledger_fails_closed_and_unknown_inventory_blocks_resident_only() {
        let h = Harness::new();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let errors = || Observation {
            devices: vec![],
            blind: vec!["ios:".into(), "android:".into()],
            errors: vec!["probe failed".into()],
        };
        let native = h
            .broker
            .transaction(a, acquisition(build(), None), errors())
            .unwrap();
        assert!(granted(&native, id(&native)));
        let resident = h
            .broker
            .transaction(b, acquisition(ios(), None), errors())
            .unwrap();
        assert!(!granted(&resident, id(&resident)));
        fs::write(h.broker.root.join("policy.json"), b"broken").unwrap();
        assert!(
            h.broker
                .transaction(
                    a,
                    ResourceOperation::Status { id: None },
                    Observation::default()
                )
                .is_err()
        );
        fs::remove_file(h.broker.root.join("policy.json")).unwrap();
        fs::write(h.broker.root.join("state.json"), b"broken").unwrap();
        assert!(
            h.broker
                .transaction(
                    a,
                    ResourceOperation::Status { id: None },
                    Observation::default()
                )
                .is_err()
        );
        assert_eq!(
            fs::read(h.broker.root.join("state.json")).unwrap(),
            b"broken"
        );
    }

    #[test]
    fn android_inventory_recognizes_avds_and_unknown_emulators_without_claiming_them() {
        assert_eq!(
            android_devices(
                "/sdk/emulator /sdk/emulator -avd Pixel\nqemu-system-aarch64 qemu-system-aarch64 @Tablet\nqemu-system-x86_64 qemu-system-x86_64\n/bin/sh sh -c emulator"
            ),
            vec!["android:Pixel", "android:Tablet", "android:unknown"]
        );
    }

    #[test]
    fn capacity_policy_and_exclusive_device_names_are_validated() {
        let h = Harness::new();
        let task = Uuid::new_v4();
        fs::create_dir_all(&h.broker.root).unwrap();
        fs::write(
            h.broker.root.join("policy.json"),
            serde_json::to_vec(&ResourcePolicy {
                native_builds: 2,
                ..Default::default()
            })
            .unwrap(),
        )
        .unwrap();
        let a = h.acquire(task, build());
        let b = h.acquire(Uuid::new_v4(), build());
        assert!(granted(&a, id(&a)));
        assert!(granted(&b, id(&b)));
        assert!(
            h.broker
                .transaction(
                    Uuid::new_v4(),
                    acquisition(
                        ResourceSet {
                            native_builds: 3,
                            ..Default::default()
                        },
                        None
                    ),
                    Observation::default()
                )
                .is_err()
        );
        assert!(
            h.broker
                .transaction(
                    Uuid::new_v4(),
                    acquisition(
                        ResourceSet {
                            exclusive: vec!["ios:bad".into()],
                            ..Default::default()
                        },
                        None
                    ),
                    Observation::default()
                )
                .is_err()
        );
    }

    #[test]
    #[cfg(unix)]
    fn reanchored_lease_survives_daemon_death_and_ends_with_its_owner() {
        let h = Harness::new();
        let task = Uuid::new_v4();
        let first = h.acquire(task, build());
        let id = id(&first);
        // The lease moves its liveness anchor onto a surviving owner —
        // a live helper process stands in for the runtime host.
        let mut owner = Workload::start();
        h.op(
            task,
            ResourceOperation::Reanchor {
                id,
                owner_pid: owner.0.id(),
            },
        );
        // The transacting daemon dies — the lease stays live on its owner.
        h.mutate(|ledger| {
            let row = ledger.reservations.iter_mut().find(|r| r.id == id).unwrap();
            assert_eq!(row.owner_pid, Some(owner.0.id()));
            row.daemon_pid = u32::MAX / 2;
        });
        let status = h.op(task, ResourceOperation::Status { id: None });
        let row = status.reservations.iter().find(|r| r.id == id).unwrap();
        assert!(row.granted_at.is_some() && !row.cancelled && !row.released);

        // A lease whose owner also dies ends honestly.
        owner.stop();
        assert!(
            h.op(task, ResourceOperation::Status { id: None })
                .reservations
                .iter()
                .all(|r| r.id != id)
        );
    }

    #[test]
    #[cfg(unix)]
    fn reanchor_moves_daemon_held_rows_but_keeps_agent_holders() {
        let h = Harness::new();
        let task = Uuid::new_v4();
        // A daemon-held (admission-style) row — holder is the daemon itself.
        let held = h.acquire(task, build());
        let held_id = id(&held);
        // An agent-held row whose CLI outlives the daemon.
        let mut workload = Workload::start();
        let agent_task = Uuid::new_v4();
        let agent = h.op(
            agent_task,
            ResourceOperation::Acquire {
                resources: build(),
                purpose: "simulated test".into(),
                holder_pid: workload.0.id(),
                wait_seconds: 60,
                parent: None,
            },
        );
        let agent_id = id(&agent);
        h.op(
            task,
            ResourceOperation::Reanchor {
                id: held_id,
                owner_pid: std::process::id(),
            },
        );
        h.op(
            agent_task,
            ResourceOperation::Reanchor {
                id: agent_id,
                owner_pid: std::process::id(),
            },
        );
        // Now the transacting daemon dies: the daemon-held row answers
        // liveness through its surviving owner, and the agent-held row
        // keeps its own CLI as the anchor.
        h.mutate(|ledger| {
            for row in ledger
                .reservations
                .iter_mut()
                .filter(|r| r.id == held_id || r.id == agent_id)
            {
                row.daemon_pid = u32::MAX / 2;
            }
        });
        let status = h.op(task, ResourceOperation::Status { id: None });
        assert!(
            status
                .reservations
                .iter()
                .any(|r| r.id == held_id && !r.cancelled)
        );
        assert!(
            status
                .reservations
                .iter()
                .any(|r| r.id == agent_id && !r.cancelled)
        );
        // Agent holder death still ends its own row even under a live owner.
        workload.stop();
        let status = h.op(task, ResourceOperation::Status { id: None });
        assert!(status.reservations.iter().all(|r| r.id != agent_id));
        assert!(
            status
                .reservations
                .iter()
                .any(|r| r.id == held_id && !r.cancelled)
        );
    }

    #[test]
    fn reanchor_refuses_dead_owners_foreign_tasks_and_dead_rows() {
        let h = Harness::new();
        let task = Uuid::new_v4();
        let first = h.acquire(task, build());
        let id = id(&first);
        // A dead pid can never become a surviving owner.
        assert!(
            h.broker
                .transaction(
                    task,
                    ResourceOperation::Reanchor {
                        id,
                        owner_pid: u32::MAX / 2
                    },
                    Observation::default()
                )
                .is_err()
        );
        // Ownership fencing — no other task may touch the lease.
        assert!(
            h.broker
                .transaction(
                    Uuid::new_v4(),
                    ResourceOperation::Reanchor {
                        id,
                        owner_pid: std::process::id()
                    },
                    Observation::default()
                )
                .is_err()
        );
        // Cancelled or released rows stay dead.
        h.op(task, ResourceOperation::Cancel { id });
        assert!(
            h.broker
                .transaction(
                    task,
                    ResourceOperation::Reanchor {
                        id,
                        owner_pid: std::process::id()
                    },
                    Observation::default()
                )
                .is_err()
        );
    }

    /// A wait reason names the real blockers: the granted row holding an
    /// identical exclusive key, or each exhausted pool with every
    /// reservation retaining it — including released rows whose workload
    /// group or device still occupies capacity.
    #[test]
    #[cfg(unix)]
    fn wait_reason_names_the_exclusive_holder_and_every_pool_retainer() {
        const IOS: &str = "ios:91D40099-A056-497D-A572-ADDDFD6A8F23";
        // The inventory reports B's simulator only after B is granted.
        let observed = || Observation {
            devices: vec![IOS.into()],
            blind: vec![],
            errors: vec![],
        };
        let h = Harness::new();
        h.broker
            .set_policy(&ResourcePolicy {
                resident_devices: 2,
                native_builds: 3,
                desktop_input: 1,
            })
            .unwrap();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let c = Uuid::new_v4();
        let set = |exclusive: &str, resident: u32, builds: u32| ResourceSet {
            exclusive: vec![exclusive.into()],
            resident_devices: resident,
            native_builds: builds,
            desktop_input: 0,
        };
        let acquire = |task: Uuid, resources: ResourceSet, observation: Observation| {
            h.broker
                .transaction(task, acquisition(resources, None), observation)
                .unwrap()
        };
        let op = |task: Uuid, operation: ResourceOperation| {
            h.broker.transaction(task, operation, observed()).unwrap()
        };
        let row = |status: &ResourceStatus, id: Uuid| {
            status
                .reservations
                .iter()
                .find(|r| r.id == id)
                .unwrap()
                .clone()
        };

        let first = acquire(
            a,
            set("android:octane-tuneful-conch", 1, 1),
            Observation::default(),
        );
        let a_id = id(&first);
        assert!(granted(&first, a_id));
        let mut workload = Workload::start();
        h.broker
            .transaction(
                a,
                ResourceOperation::Attach {
                    id: a_id,
                    workload_pid: workload.0.id(),
                },
                Observation::default(),
            )
            .unwrap();
        // B's iOS claim grants while the device has not been observed.
        let second = acquire(b, set(IOS, 1, 0), Observation::default());
        let b_id = id(&second);
        assert!(granted(&second, b_id));
        // A's holder stays alive (this test process), so the released row
        // is retained by its workload group; B's by the booted simulator.
        op(a, ResourceOperation::Release { id: a_id });
        op(b, ResourceOperation::Release { id: b_id });

        let parked = acquire(c, set("android:905d3a9e", 1, 0), observed());
        let parked_id = id(&parked);
        assert!(!granted(&parked, parked_id));
        let expected_pool = format!(
            "resident devices 2/2 held by task {a} (released; workload process \
             group {} still running), task {b} (released; device {IOS} retained)",
            workload.0.id()
        );
        assert_eq!(
            row(&parked, parked_id).waiting_on.as_deref(),
            Some(expected_pool.as_str())
        );
        op(c, ResourceOperation::Cancel { id: parked_id });
        // A Linux VM draws on the same resident pool and names it identically.
        let vm = acquire(c, set("linux:webkitgtk", 1, 0), observed());
        let vm_id = id(&vm);
        assert!(!granted(&vm, vm_id));
        assert_eq!(
            row(&vm, vm_id).waiting_on.as_deref(),
            Some(expected_pool.as_str())
        );
        op(c, ResourceOperation::Cancel { id: vm_id });
        // A physical device is a plain lock: no resident claim, it grants.
        let phone = acquire(
            c,
            ResourceSet {
                exclusive: vec!["device:905d3a9e".into()],
                ..Default::default()
            },
            observed(),
        );
        let phone_id = id(&phone);
        assert!(granted(&phone, phone_id));
        op(c, ResourceOperation::Release { id: phone_id });

        // The identical exclusive key names its own holder, not the pool.
        let again = acquire(b, set(IOS, 1, 0), observed());
        let again_id = id(&again);
        assert!(!granted(&again, again_id));
        assert_eq!(
            row(&again, again_id).waiting_on.as_deref(),
            Some(
                format!("device {IOS} held by task {b} (released; device {IOS} retained)").as_str()
            )
        );
        workload.stop();
    }

    /// A holder that dies uncatchably never stops its workload's process
    /// group — the broker SIGTERMs the orphan, keeps the row until the
    /// group exits, and only then frees the capacity.
    #[test]
    #[cfg(unix)]
    fn orphaned_workload_is_terminated_after_its_holder_dies() {
        use std::os::unix::process::ExitStatusExt;
        let h = Harness::new();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let first = h.acquire(a, build());
        let first_id = id(&first);
        let mut workload = Workload::start();
        let attached = h.op(
            a,
            ResourceOperation::Attach {
                id: first_id,
                workload_pid: workload.0.id(),
            },
        );
        assert!(
            attached
                .reservations
                .iter()
                .find(|r| r.id == first_id)
                .unwrap()
                .workload_started
                .is_some()
        );
        // The runner died without stopping its group.
        h.mutate(|l| l.reservations[0].holder_pid = u32::MAX / 2);
        let second = h.acquire(b, build());
        let second_id = id(&second);
        assert!(!granted(&second, second_id));
        let row = second
            .reservations
            .iter()
            .find(|r| r.id == first_id)
            .unwrap();
        assert!(row.cancelled);
        assert!(row.reap_signalled_at.is_some());
        assert_eq!(workload.0.wait().unwrap().signal(), Some(libc::SIGTERM));
        let status = h.op(b, ResourceOperation::Status { id: None });
        assert!(granted(&status, second_id));
    }

    /// An orphan that ignores SIGTERM is escalated to SIGKILL once the
    /// grace period has elapsed.
    #[test]
    #[cfg(unix)]
    fn orphan_ignoring_term_is_killed_after_grace() {
        use std::os::unix::process::{CommandExt, ExitStatusExt};
        let h = Harness::new();
        let a = Uuid::new_v4();
        let first = h.acquire(a, build());
        let first_id = id(&first);
        // Install SIG_IGN before spawn returns; a shell trap can race the
        // broker's first TERM. The ignored disposition survives exec.
        let mut command = Command::new("/bin/sleep");
        command.arg("30").process_group(0);
        // SAFETY: the child hook only calls async-signal-safe signal and
        // reads errno on failure; it does not allocate or acquire locks.
        unsafe {
            command.pre_exec(|| {
                if libc::signal(libc::SIGTERM, libc::SIG_IGN) == libc::SIG_ERR {
                    Err(std::io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
        let mut workload = Workload(command.spawn().unwrap());
        h.op(
            a,
            ResourceOperation::Attach {
                id: first_id,
                workload_pid: workload.0.id(),
            },
        );
        h.mutate(|l| l.reservations[0].holder_pid = u32::MAX / 2);
        let signalled = h.op(a, ResourceOperation::Status { id: None });
        let row = signalled
            .reservations
            .iter()
            .find(|r| r.id == first_id)
            .unwrap();
        assert!(row.reap_signalled_at.is_some());
        assert!(workload.0.try_wait().unwrap().is_none());
        // Backdate the TERM so the next transaction sees the grace elapsed.
        h.mutate(|l| l.reservations[0].reap_signalled_at = Some(0));
        h.op(a, ResourceOperation::Status { id: None });
        assert_eq!(workload.0.wait().unwrap().signal(), Some(libc::SIGKILL));
    }

    /// Without a birth stamp matching the group leader, the broker never
    /// signals: a mismatched stamp means a reused PID, and a missing
    /// stamp means a row written before the fence existed.
    #[test]
    #[cfg(unix)]
    fn unfenced_workloads_are_never_signalled() {
        let h = Harness::new();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let first = h.acquire(a, build());
        let first_id = id(&first);
        let mut workload = Workload::start();
        h.op(
            a,
            ResourceOperation::Attach {
                id: first_id,
                workload_pid: workload.0.id(),
            },
        );
        // A stamp that is not this leader's: signalling stays fenced.
        h.mutate(|l| {
            let r = &mut l.reservations[0];
            r.holder_pid = u32::MAX / 2;
            r.workload_started = Some(1);
        });
        let second = h.acquire(b, build());
        let second_id = id(&second);
        assert!(!granted(&second, second_id));
        let row = second
            .reservations
            .iter()
            .find(|r| r.id == first_id)
            .unwrap();
        assert!(row.reap_signalled_at.is_none());
        assert!(workload.0.try_wait().unwrap().is_none());
        // Rows written before stamps existed are never signalled either.
        h.mutate(|l| {
            let r = &mut l.reservations[0];
            r.workload_started = None;
        });
        let status = h.op(b, ResourceOperation::Status { id: None });
        let row = status
            .reservations
            .iter()
            .find(|r| r.id == first_id)
            .unwrap();
        assert!(row.reap_signalled_at.is_none());
        assert!(!granted(&status, second_id));
        assert!(workload.0.try_wait().unwrap().is_none());
        workload.stop();
    }
}

#[cfg(test)]
mod retention_tests {
    use super::*;
    #[test]
    fn retained_idle_device_releases_build_and_desktop_capacity() {
        let root = std::env::temp_dir().join(format!("goddard-broker-retain-{}", Uuid::new_v4()));
        let broker = Broker { root: root.clone() };
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let device = "ios:00000000-0000-0000-0000-000000000001".to_string();
        let observation = || Observation {
            devices: vec![device.clone()],
            blind: vec![],
            errors: vec![],
        };
        let first = broker
            .transaction(
                a,
                ResourceOperation::Acquire {
                    resources: ResourceSet {
                        exclusive: vec![device.clone()],
                        resident_devices: 1,
                        native_builds: 1,
                        desktop_input: 1,
                    },
                    purpose: "mixed phase".into(),
                    holder_pid: std::process::id(),
                    wait_seconds: 60,
                    parent: None,
                },
                Observation::default(),
            )
            .unwrap();
        broker
            .transaction(
                a,
                ResourceOperation::Release {
                    id: first.request_id.unwrap(),
                },
                observation(),
            )
            .unwrap();
        let next = broker
            .transaction(
                b,
                ResourceOperation::Acquire {
                    resources: ResourceSet {
                        native_builds: 1,
                        desktop_input: 1,
                        ..Default::default()
                    },
                    purpose: "next build".into(),
                    holder_pid: std::process::id(),
                    wait_seconds: 60,
                    parent: None,
                },
                observation(),
            )
            .unwrap();
        assert!(
            next.reservations
                .iter()
                .find(|r| r.id == next.request_id.unwrap())
                .unwrap()
                .granted_at
                .is_some()
        );
        let retained = next
            .reservations
            .iter()
            .find(|r| r.id == first.request_id.unwrap())
            .unwrap();
        assert_eq!(retained.resources.resident_devices, 1);
        assert_eq!(retained.resources.native_builds, 0);
        assert_eq!(retained.resources.desktop_input, 0);
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod process_tests {
    use super::*;
    use std::{
        process::{Command, Stdio},
        time::{Duration, Instant},
    };

    #[test]
    fn process_worker() {
        let Some(root) = std::env::var_os("GODDARD_TEST_BROKER_ROOT") else {
            return;
        };
        let broker = Broker {
            root: PathBuf::from(root),
        };
        let task: Uuid = std::env::var("GODDARD_TEST_BROKER_TASK")
            .unwrap()
            .parse()
            .unwrap();
        broker
            .transaction(
                task,
                ResourceOperation::Acquire {
                    resources: ResourceSet {
                        native_builds: 1,
                        ..Default::default()
                    },
                    purpose: format!("project {}", std::env::current_dir().unwrap().display()),
                    holder_pid: std::process::id(),
                    wait_seconds: 60,
                    parent: None,
                },
                Observation::default(),
            )
            .unwrap();
        fs::write(broker.root.join(format!("ready-{task}")), b"").unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while !broker.root.join("done").exists() {
            assert!(Instant::now() < deadline, "cross-process harness timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn separate_processes_in_different_project_directories_share_authority() {
        let root = std::env::temp_dir().join(format!("goddard-broker-process-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let mut children = Vec::new();
        for index in 0..4 {
            let project = root.join(format!("project-{index}"));
            fs::create_dir(&project).unwrap();
            let task = Uuid::new_v4();
            let child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "resource_broker::process_tests::process_worker"])
                .current_dir(project)
                .env("GODDARD_TEST_BROKER_ROOT", &root)
                .env("GODDARD_TEST_BROKER_TASK", task.to_string())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            children.push((task, child));
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        while children
            .iter()
            .any(|(task, _)| !root.join(format!("ready-{task}")).exists())
        {
            if Instant::now() >= deadline {
                for (_, child) in &mut children {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                panic!("cross-process acquisitions timed out");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let broker = Broker { root: root.clone() };
        let status = broker
            .transaction(
                Uuid::new_v4(),
                ResourceOperation::Status { id: None },
                Observation::default(),
            )
            .unwrap();
        // Clean child workloads before assertions so even a failed assertion leaves no processes.
        fs::write(root.join("done"), b"").unwrap();
        for (_, mut child) in children {
            assert!(child.wait().unwrap().success());
        }
        assert_eq!(status.reservations.len(), 4);
        assert_eq!(
            status
                .reservations
                .iter()
                .filter(|r| r.granted_at.is_some())
                .count(),
            1
        );
        assert_eq!(
            broker
                .transaction(
                    Uuid::new_v4(),
                    ResourceOperation::Status { id: None },
                    Observation::default()
                )
                .unwrap()
                .reservations
                .len(),
            0
        );
        fs::remove_dir_all(root).unwrap();
    }
}
