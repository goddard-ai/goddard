//! Shell runner: acquire once, wait without model retries, register a gated process
//! group before exec, and keep supervising until it exits or ownership is revoked.
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use uuid::Uuid;
use waku_protocol::{Command, ResponsePayload, RpcError, RpcErrorCode, resources::*};

static INTERRUPTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(unix)]
extern "C" fn interrupt(_: libc::c_int) {
    INTERRUPTED.store(true, std::sync::atomic::Ordering::Relaxed);
}
fn interrupted() -> bool {
    INTERRUPTED.load(std::sync::atomic::Ordering::Relaxed)
}

const PARENT_ENV: &str = waku_protocol::AGENT_RESOURCE_RESERVATION_ENV;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Acquire {
    resources: ResourceSet,
    purpose: String,
    #[serde(default = "default_wait")]
    wait_seconds: u32,
    #[serde(default)]
    parent: Option<Uuid>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    id: Uuid,
}

fn request(operation: ResourceOperation) -> Result<ResourceStatus> {
    match super::connect()?.request(
        super::request_session_id(),
        Uuid::nil(),
        Command::AgentResources { operation },
    )? {
        ResponsePayload::AgentResources { status } => Ok(status),
        other => bail!("unexpected resource response: {other:?}"),
    }
}

fn is_admission_busy(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<RpcError>()
        .is_some_and(|rpc| rpc.code == Some(RpcErrorCode::AdmissionBusy))
}

fn is_unsupported_lease_status(error: &anyhow::Error) -> bool {
    error.downcast_ref::<RpcError>().is_some_and(|rpc| {
        rpc.code.is_none()
            && rpc
                .message
                .starts_with("daemon could not decode request: unknown variant `lease_status`")
    })
}

fn reservation(status: &ResourceStatus, id: Uuid) -> Result<&Reservation> {
    status
        .reservations
        .iter()
        .find(|r| r.id == id)
        .context("reservation ended or wait timed out")
}
fn acquire(mut payload: Acquire, holder_pid: u32) -> Result<(Uuid, bool, bool)> {
    if payload.parent.is_none() {
        payload.parent = std::env::var(PARENT_ENV)
            .ok()
            .map(|value| value.parse())
            .transpose()
            .context("invalid inherited resource reservation")?;
    }
    let mut status = request(ResourceOperation::Acquire {
        resources: payload.resources,
        purpose: payload.purpose,
        holder_pid,
        wait_seconds: payload.wait_seconds,
        parent: payload.parent,
    })?;
    let id = status.request_id.context("broker omitted reservation id")?;
    let borrowed = status.borrowed;
    let deadline = Instant::now() + Duration::from_secs(u64::from(payload.wait_seconds));
    let mut last_title = String::new();
    loop {
        if interrupted() {
            let _ = request(ResourceOperation::Cancel { id });
            bail!("resource wait interrupted");
        }
        let r = match reservation(&status, id) {
            Ok(r) => r,
            // The broker drops an expired parked row before the CLI's own
            // deadline fires — that is a timeout, not a missing row.
            Err(_) if Instant::now() + Duration::from_secs(2) >= deadline => {
                bail!(
                    "resource wait timed out after {}s [request {id}]; last wait: {last_title}",
                    payload.wait_seconds
                );
            }
            Err(_) => {
                bail!(
                    "reservation ended before it was granted (cancelled or holder exited) [request {id}]"
                )
            }
        };
        if r.cancelled || r.released {
            bail!("reservation cancelled");
        }
        if r.granted_at.is_some() {
            return Ok((id, borrowed, r.turn_id.is_some()));
        }
        let title = r.waiting_title();
        if title != last_title {
            eprintln!("{title} [request {id}]");
            last_title = title;
        }
        if Instant::now() >= deadline {
            let _ = request(ResourceOperation::Cancel { id });
            bail!("resource wait timed out [request {id}]");
        }
        std::thread::sleep(Duration::from_millis(500));
        match request(ResourceOperation::Status { id: Some(id) }) {
            Ok(next) => status = next,
            // The poll never ran. Keep waiting on the same reservation
            // and let the usual interruption and timeout checks cancel it.
            Err(error) if is_admission_busy(&error) => continue,
            Err(error) => return Err(error),
        }
    }
}

fn finish(id: Uuid, holder_pid: u32) -> Result<()> {
    request(ResourceOperation::Finish { id, holder_pid })
        .context("could not keep the reservation for this turn")?;
    Ok(())
}

pub fn command(mut arguments: impl Iterator<Item = String>) -> Result<()> {
    #[cfg(unix)]
    unsafe {
        let handler = interrupt as *const () as libc::sighandler_t;
        libc::signal(libc::SIGINT, handler);
        libc::signal(libc::SIGTERM, handler);
    }
    let action = arguments
        .next()
        .context("resource requires acquire, run, release, cancel, or status")?;
    #[cfg(not(unix))]
    bail!("resource supervision currently requires a Unix host");
    match action.as_str() {
        "status" => {
            if arguments.next().is_some() {
                bail!("resource status takes no arguments");
            }
            super::print_output(&serde_json::to_string_pretty(&request(
                ResourceOperation::Status { id: None },
            )?)?);
        }
        "release" | "cancel" => {
            let payload = Id {
                id: arguments
                    .next()
                    .context("expected reservation UUID")?
                    .parse()
                    .context("invalid reservation UUID")?,
            };
            if arguments.next().is_some() {
                bail!("expected exactly one reservation UUID");
            }
            // Nested tooling must not release the outer command's ownership.
            if std::env::var(PARENT_ENV).ok().as_deref() == Some(&payload.id.to_string()) {
                bail!("nested tooling cannot release or cancel its inherited reservation");
            }
            let operation = if action == "release" {
                ResourceOperation::Release { id: payload.id }
            } else {
                ResourceOperation::Cancel { id: payload.id }
            };
            super::print_output(&serde_json::to_string_pretty(&request(operation)?)?);
        }
        "acquire" | "run" => {
            let all: Vec<String> = arguments.collect();
            let split = all.iter().position(|arg| arg == "--").unwrap_or(all.len());
            let (_, opts) = super::flags(all[..split].to_vec(), &["json", "json-file"], false)?;
            let payload: Acquire = serde_json::from_str(&super::json_input(&opts)?)
                .context("invalid resource request data")?;
            let mut arguments = all[split..].iter().cloned();
            if action == "acquire" {
                if arguments.next().is_some() {
                    bail!("resource acquire accepts only --json or --json-file request data");
                }
                #[cfg(unix)]
                let holder = unsafe { libc::getppid() as u32 };
                #[cfg(not(unix))]
                let holder = std::process::id();
                let (id, borrowed, turn_scoped) = acquire(payload, holder)?;
                if turn_scoped && !borrowed {
                    finish(id, holder)?;
                }
                super::print_output(
                    &serde_json::json!({"id": id, "borrowed": borrowed}).to_string(),
                );
            } else {
                if arguments.next().as_deref() != Some("--") {
                    bail!("resource run requires -- followed by an executable and arguments");
                }
                let argv: Vec<_> = arguments.collect();
                if argv.is_empty() {
                    bail!("resource run requires a command");
                }
                let (id, borrowed, turn_scoped) = acquire(payload, std::process::id())?;
                #[cfg(unix)]
                run(id, borrowed, turn_scoped, argv)?;
            }
        }
        _ => bail!("unknown resource action {action}"),
    }
    Ok(())
}

#[cfg(unix)]
fn child_exited_without_reaping(pid: u32) -> std::io::Result<bool> {
    // SAFETY: siginfo_t is C data made of integers and raw pointers. Zeroing
    // it also distinguishes WNOHANG's no-change result on older platforms.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: pid is our unreaped child and info is writable. WNOWAIT
    // observes termination while retaining the PID for group cleanup.
    let result = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if result == -1 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(info.si_signo == libc::SIGCHLD)
    }
}

#[cfg(unix)]
fn run(id: Uuid, borrowed: bool, turn_scoped: bool, argv: Vec<String>) -> Result<()> {
    use std::{
        os::unix::{fs::DirBuilderExt, process::CommandExt},
        process::Command,
    };
    if borrowed {
        // The outer process group and supervisor already cover the nested command.
        let status = Command::new(&argv[0]).args(&argv[1..]).status()?;
        std::process::exit(status.code().unwrap_or(1));
    }
    let gate = std::env::temp_dir().join(format!("goddard-resource-{}", Uuid::new_v4()));
    std::fs::DirBuilder::new().mode(0o700).create(&gate)?;
    let result = (|| -> Result<i32> {
        let mut child = Command::new(std::env::current_exe()?)
            .arg("__resource_exec")
            .arg(&gate)
            .arg(serde_json::to_string(&argv)?)
            .env(PARENT_ENV, id.to_string())
            .process_group(0)
            .spawn()?;
        let pid = child.id();
        // Child cannot start user tooling until its process group is durably recorded.
        let attached = match request(ResourceOperation::Attach {
            id,
            workload_pid: pid,
        }) {
            Ok(status) => status,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        let mut lease_status = if attached.lease_status_supported {
            ResourceOperation::LeaseStatus { id }
        } else {
            ResourceOperation::Status { id: Some(id) }
        };
        std::fs::write(gate.join("go"), b"")?;
        let mut admission_busy: Option<(Instant, anyhow::Error)> = None;
        let mut admission_backoff = Duration::from_millis(50);
        loop {
            if turn_scoped {
                match child_exited_without_reaping(pid) {
                    Ok(true) => {
                        // Finish must leave the reservation clear for another
                        // command. Stop leftover descendants before reaping
                        // the leader, while its PID still identifies our group.
                        // SAFETY: the child is still unreaped.
                        unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
                        let code = child.wait()?.code().unwrap_or(1);
                        // Reaping the leader can finish before its descendants
                        // exit. Give them time to drain before handing back the
                        // claim. The broker verifies the group again on Finish.
                        let deadline = Instant::now() + Duration::from_secs(2);
                        while Instant::now() < deadline {
                            // SAFETY: signal 0 only checks for the group.
                            if unsafe { libc::kill(-(pid as i32), 0) } != 0 {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        return Ok(code);
                    }
                    Ok(false) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(error) => return Err(error.into()),
                }
            } else if let Some(status) = child.try_wait()? {
                return Ok(status.code().unwrap_or(1));
            }
            let started = Instant::now();
            let (admission_deadline, previous_error) = match admission_busy.take() {
                Some((deadline, error)) => (deadline, Some(error)),
                None => (started + Duration::from_secs(5), None),
            };
            let observation = if interrupted() {
                Ok(true)
            } else if let Some(error) = previous_error.filter(|_| started >= admission_deadline) {
                Err(error)
            } else {
                let result = match request(lease_status.clone()) {
                    Err(error)
                        if matches!(lease_status, ResourceOperation::LeaseStatus { .. })
                            && is_unsupported_lease_status(&error) =>
                    {
                        // Each poll reconnects, so Attach may have reached a
                        // newer daemon than the one serving this request.
                        lease_status = ResourceOperation::Status { id: Some(id) };
                        request(lease_status.clone())
                    }
                    result => result,
                };
                result.and_then(|s| Ok(interrupted() || reservation(&s, id)?.cancelled))
            };
            let stop_error = match observation {
                Ok(false) => {
                    admission_backoff = Duration::from_millis(50);
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                }
                Err(error)
                    if !interrupted()
                        && Instant::now() < admission_deadline
                        && is_admission_busy(&error) =>
                {
                    // A pre-execution refusal is not loss of ownership. Keep
                    // the old admission tolerance while checking completion
                    // and interruption between bounded status-only retries.
                    let remaining = admission_deadline.saturating_duration_since(Instant::now());
                    std::thread::sleep(admission_backoff.min(remaining));
                    admission_backoff = (admission_backoff * 2).min(Duration::from_millis(200));
                    admission_busy = Some((admission_deadline, error));
                    continue;
                }
                Ok(true) => None,
                // Authentication, ownership and transport failures remain
                // terminal; mutating resource operations are never retried.
                Err(error) => Some(error),
            };
            // SAFETY: this is the child process group created above. Its
            // leader remains unreaped, preventing PID reuse before the signal.
            unsafe {
                libc::kill(-(pid as i32), libc::SIGTERM);
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                match child_exited_without_reaping(pid) {
                    Ok(true) => break,
                    Ok(false) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(error) => {
                        return Err(error)
                            .context("could not observe supervised workload shutdown");
                    }
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            // A leader may exit while descendants are still running. Stop
            // the whole group before reaping, while its PID cannot be reused.
            // SAFETY: the same owned leader has not been reaped.
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
            child.wait().context("could not reap supervised workload")?;
            if let Some(error) = stop_error {
                return Err(error.context("resource supervision failed; workload stopped"));
            }
            bail!("resource workload cancelled");
        }
    })();
    let _ = std::fs::remove_dir_all(gate);
    if turn_scoped && result.is_ok() && !interrupted() {
        finish(id, std::process::id())?;
    } else {
        let _ = request(ResourceOperation::Release { id });
    }
    match result {
        Ok(code) => std::process::exit(code),
        Err(error) => Err(error),
    }
}

/// Private exec gate. Uses inherited standard streams so shell pipelines stay usable.
#[cfg(unix)]
pub fn exec_child(mut arguments: impl Iterator<Item = String>) -> Result<()> {
    use std::{os::unix::process::CommandExt, process::Command};
    let gate = PathBuf::from(arguments.next().context("missing gate")?);
    let argv: Vec<String> = serde_json::from_str(&arguments.next().context("missing argv")?)?;
    let parent = unsafe { libc::getppid() };
    let deadline = Instant::now() + Duration::from_secs(30);
    while !gate.join("go").exists() {
        if Instant::now() >= deadline || unsafe { libc::getppid() } != parent {
            bail!("workload registration abandoned");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let program = argv.first().context("empty argv")?;
    Err(Command::new(program).args(&argv[1..]).exec().into())
}
