use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use waku_protocol::scratch::{ScratchEntry, ScratchOperation};
use waku_protocol::workspace::ReclaimFailure;

/// How many named directories one task's scratch pool holds — bounds the
/// directory a sweep or `list` ever walks.
const MAX_SCRATCH_ENTRIES: usize = 64;

/// Characters a scratch name may carry — no separators or parent hops, so
/// a name can never address outside the task's pool.
fn valid_scratch_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name != "."
        && name != ".."
        && name.bytes().all(
            |byte| matches!(byte, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'_' | b'-'),
        )
}

/// Mark `scratch/` out of Time Machine's reach — the pool is reproducible
/// output, so backing it up buys nothing. Best-effort like every cleanup
/// here; an unsupported filesystem just keeps its backups.
#[cfg(target_os = "macos")]
fn exclude_scratch_from_backup(root: &Path) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = CString::new(root.as_os_str().as_bytes()) else {
        return;
    };
    const NAME: &[u8] = b"com.apple.metadata:com_apple_backup_excludeItem\0";
    const VALUE: &[u8] = b"com.apple.backupd";
    // SAFETY: both C strings are NUL-terminated by construction and
    // outlive the call; `value` is only read.
    unsafe {
        libc::setxattr(
            path.as_ptr(),
            NAME.as_ptr().cast(),
            VALUE.as_ptr().cast(),
            VALUE.len(),
            0,
            0,
        );
    }
}

#[cfg(not(target_os = "macos"))]
fn exclude_scratch_from_backup(_root: &Path) {}

fn scratch_entries(pool: &Path) -> Vec<ScratchEntry> {
    let mut entries: Vec<ScratchEntry> = match std::fs::read_dir(pool) {
        Ok(read) => read
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .filter_map(|entry| {
                entry.file_name().to_str().map(|name| ScratchEntry {
                    name: name.to_owned(),
                    path: entry.path(),
                })
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    entries
}

impl WakuBackend {
    /// `<data dir>/scratch` — every task's pool lives under it keyed by
    /// root task id, so a sweep attributes directories without stored
    /// state.
    fn scratch_root(&self) -> PathBuf {
        self.data_dir.join("scratch")
    }

    /// The task a scratch pool belongs to: the calling session's root
    /// ancestor, so side chats share their parent's pool. `Err` when the
    /// session is unknown, its ancestry is broken, or the root task is
    /// archived — a swept pool must not silently reappear under a dead
    /// owner.
    fn scratch_task(&self, session_id: Uuid) -> anyhow::Result<Uuid> {
        let state = self.task_state.lock();
        let mut id = session_id;
        for _ in 0..32 {
            let session = state
                .sessions
                .iter()
                .find(|session| session.id == id)
                .ok_or_else(|| anyhow!("unknown task {id}"))?;
            match session.side_chat_of {
                Some(parent) => id = parent,
                None if session.archived_at.is_some() => {
                    bail!("task {id} is archived")
                }
                None => return Ok(id),
            }
        }
        bail!("task {session_id} has a cyclic side-chat ancestry")
    }

    /// `goddard-agent scratch` — ensure or list the calling task's
    /// scratch directories. Creation is the agent's declaration that the
    /// contents are reproducible, which is why archive and removal may
    /// drop the pool without the worktree's dirty-work check.
    pub(super) fn agent_scratch(
        &self,
        agent: Option<Uuid>,
        session_id: Uuid,
        operation: ScratchOperation,
    ) -> anyhow::Result<ResponsePayload> {
        let caller = agent
            .or_else(|| {
                (!session_id.is_nil() && self.known_session(session_id)).then_some(session_id)
            })
            .ok_or_else(|| anyhow!("scratch requires a scoped task credential"))?;
        let pool = self
            .scratch_root()
            .join(self.scratch_task(caller)?.to_string());
        match operation {
            ScratchOperation::Get { name } => {
                let path = match &name {
                    Some(name) => {
                        if !valid_scratch_name(name) {
                            bail!("invalid scratch name `{name}` — use 1–64 of [A-Za-z0-9._-]");
                        }
                        let entries = scratch_entries(&pool);
                        if entries.len() >= MAX_SCRATCH_ENTRIES
                            && !entries.iter().any(|entry| &entry.name == name)
                        {
                            bail!("task scratch pool is full ({MAX_SCRATCH_ENTRIES} entries)");
                        }
                        pool.join(name)
                    }
                    None => pool.clone(),
                };
                std::fs::create_dir_all(&path).with_context(|| {
                    format!("could not create scratch directory {}", path.display())
                })?;
                exclude_scratch_from_backup(&self.scratch_root());
                Ok(ResponsePayload::AgentScratch {
                    path,
                    entries: Vec::new(),
                })
            }
            ScratchOperation::List => Ok(ResponsePayload::AgentScratch {
                entries: scratch_entries(&pool),
                path: pool,
            }),
        }
    }

    /// Drop the scratch pools of `session_ids` — best-effort like the
    /// projectless workspace's removal: a busy or unwritable directory
    /// never blocks task lifecycle, and the reconcile sweep takes what's
    /// left.
    pub(super) fn drop_scratch(&self, session_ids: &[Uuid]) {
        for id in session_ids {
            let path = self.scratch_root().join(id.to_string());
            if let Err(error) = std::fs::remove_dir_all(&path)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                eprintln!(
                    "could not remove task scratch {}: {error:#}",
                    path.display()
                );
            }
        }
    }

    /// The session's pool size for `InspectTaskScratch`, or `None` when
    /// the task no longer holds one — unknown or archived owners are
    /// swept, not offered for reclaim.
    pub(super) fn inspect_task_scratch(&self, session_id: Uuid) -> WorkspaceResult {
        let path = match self.scratch_task(session_id) {
            Ok(root) => self.scratch_root().join(root.to_string()),
            Err(_) => {
                return WorkspaceResult::TaskScratch {
                    path: PathBuf::new(),
                    bytes: 0,
                };
            }
        };
        WorkspaceResult::TaskScratch {
            bytes: crate::workspace::directory_size(&path),
            path,
        }
    }

    /// `ReclaimTaskScratch` — resolve the session to its pool server-side
    /// and delete it, the scratch counterpart of `ReclaimPaths`'
    /// re-derived safe set. A task archived or removed between scan and
    /// confirm reaps nothing here: the sweep already took its pool.
    pub(super) fn reclaim_task_scratch(&self, session_id: Uuid) -> WorkspaceResult {
        let mut reclaimed_bytes = 0;
        let mut failures = Vec::new();
        if let Ok(root) = self.scratch_task(session_id) {
            let path = self.scratch_root().join(root.to_string());
            let bytes = crate::workspace::directory_size(&path);
            match std::fs::remove_dir_all(&path) {
                Ok(()) => reclaimed_bytes = bytes,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => failures.push(ReclaimFailure {
                    path,
                    error: error.to_string(),
                }),
            }
        }
        WorkspaceResult::Reclaim {
            reclaimed_bytes,
            failures,
        }
    }

    /// Startup and catalog reads trigger reconciliation without waiting for
    /// recursive deletion. Concurrent catalog reads share the in-flight sweep.
    pub(super) fn start_scratch_sweep(&self) {
        if self.scratch_sweep_running.swap(true, Ordering::AcqRel) {
            return;
        }
        let running = ScratchSweep(Arc::clone(&self.scratch_sweep_running));
        let root = self.scratch_root();
        let state = Arc::clone(&self.task_state);
        let boss = Arc::clone(&self.boss);
        let attachments = crate::attachments::AttachmentStore::new(self.data_dir.join("attachments"));
        if let Err(error) = std::thread::Builder::new()
            .name("waku-scratch-sweep".into())
            .spawn(move || {
                let _running = running;
                sweep_scratch(&root, &state);
                if let Err(error) = boss.sweep_qa_report_media(&attachments) {
                    eprintln!("could not sweep expired Guided QA draft media: {error}");
                }
            })
        {
            eprintln!("could not start task scratch sweep: {error:#}");
        }
    }
}

struct ScratchSweep(Arc<AtomicBool>);

impl Drop for ScratchSweep {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub(super) fn sweep_scratch(root: &Path, state: &Mutex<PersistedState>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let keep: HashSet<Uuid> = {
        let state = state.lock();
        let parents: HashMap<Uuid, Uuid> = state
            .sessions
            .iter()
            .filter_map(|session| Some((session.id, session.side_chat_of?)))
            .collect();
        state
            .sessions
            .iter()
            .filter(|session| session.archived_at.is_none())
            .map(|session| {
                let mut id = session.id;
                for _ in 0..32 {
                    let Some(parent) = parents.get(&id) else {
                        break;
                    };
                    id = *parent;
                }
                id
            })
            .collect()
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|name| name.parse::<Uuid>().ok()) else {
            continue;
        };
        if keep.contains(&id) || !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let path = entry.path();
        let result = if name.len() == 32 {
            // Recover a staging directory left by an interrupted sweep.
            std::fs::remove_dir_all(&path)
        } else {
            retire_scratch_pool(root, state, id, &path)
        };
        if let Err(error) = result
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("could not sweep task scratch {}: {error:#}", path.display());
        }
    }
}

fn retire_scratch_pool(
    root: &Path,
    state: &Mutex<PersistedState>,
    id: Uuid,
    path: &Path,
) -> std::io::Result<()> {
    // Task paths use hyphenated UUIDs. A staged pool is inaccessible as
    // task scratch and remains recognizable after restart.
    let staging = root.join(Uuid::new_v4().simple().to_string());
    std::fs::create_dir(&staging)?;
    let retired = {
        let state = state.lock();
        if state
            .sessions
            .iter()
            .any(|session| session.id == id && session.archived_at.is_none())
        {
            Ok(())
        } else {
            // Recheck ownership and detach as one operation with respect to
            // catalog changes. Recursive deletion happens after unlocking.
            std::fs::rename(path, staging.join("pool"))
        }
    };
    let cleanup = std::fs::remove_dir_all(&staging);
    retired.and(cleanup)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retiring_stale_scratch_preserves_a_restored_pool() {
        let root = std::env::temp_dir().join(format!("waku-scratch-restored-{}", Uuid::new_v4()));
        let mut session = AgentSession::new(Uuid::new_v4(), ProviderKind::Codex);
        let id = session.id;
        let pool = root.join(id.to_string());
        std::fs::create_dir_all(&pool).unwrap();
        let artifact = pool.join("keep");
        std::fs::write(&artifact, b"restored scratch").unwrap();
        session.archived_at = Some(crate::model::unix_time());
        let mut state = PersistedState::empty();
        state.push_session(session);
        let state = Mutex::new(state);
        // A sweep found an archived candidate before the task was restored.
        state.lock().session_mut(id).unwrap().archived_at = None;
        retire_scratch_pool(&root, &state, id, &pool).unwrap();
        let bytes = std::fs::read(artifact);
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(bytes.unwrap(), b"restored scratch");
    }
}
