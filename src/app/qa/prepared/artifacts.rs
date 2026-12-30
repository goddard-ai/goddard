//! Journal temporary payloads outside the checkout and all build inputs.
use super::{ATLAS_SCENARIO, Binding};
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;
use waku_protocol::workspace::QaCheckout;

const ADAPTER: &str = "target.mjs";
const FIXTURE: &str = "fixture.json";
const JOURNAL: &str = "manifest.json";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    binding: Binding,
    checkout: PathBuf,
    fixture_hash: [u8; 32],
    adapter_hash: [u8; 32],
}

pub(super) struct Artifacts {
    _lock: File,
    overlay: PathBuf,
    pub(super) runtime: PathBuf,
    checkout: PathBuf,
    session: Uuid,
    attempt: Uuid,
}

impl Artifacts {
    pub(super) fn create(
        storage: &Path,
        checkout: &QaCheckout,
        binding: &Binding,
        endpoint: &str,
        port: u16,
    ) -> Result<Self> {
        let checkout = fs::canonicalize(&checkout.worktree.path)?;
        let (session_dir, lock) = lock_session(storage, &checkout, binding.session)?;
        reconcile_owned(&session_dir, &checkout, binding.session)?;
        let attempt_dir = session_dir.join(binding.attempt.to_string());
        fs::create_dir(&attempt_dir)
            .context("This attempt already has artifacts. Restart with a new attempt.")?;
        let overlay = attempt_dir.join("overlay");
        let runtime = attempt_dir.join("runtime");
        fs::create_dir(&overlay)?;
        fs::create_dir(&runtime)?;

        let atlas = (binding.scenario.as_deref() == Some(ATLAS_SCENARIO)).then(|| {
            serde_json::json!({
                "route": "projects",
                "projects": [
                    {"id": "qa-cedar", "name": "Cedar", "pinned": false},
                    {"id": "qa-atlas", "name": "Atlas", "pinned": false}
                ],
                "expectedAction": "pin-atlas"
            })
        });
        let fixture = serde_json::to_vec(&serde_json::json!({
            "binding": binding,
            "endpoint": endpoint,
            "port": port,
            "atlas": atlas
        }))?;
        let adapter = include_bytes!("target.mjs");
        let manifest = Manifest {
            schema: 1,
            binding: binding.clone(),
            checkout: checkout.clone(),
            fixture_hash: Sha256::digest(&fixture).into(),
            adapter_hash: Sha256::digest(adapter).into(),
        };
        let artifacts = Self {
            _lock: lock,
            overlay,
            runtime,
            checkout,
            session: binding.session,
            attempt: binding.attempt,
        };
        let written = (|| -> Result<()> {
            // Publish ownership before materializing either payload. The
            // preflight on cleanup validates every existing owned file first.
            write_new(
                &artifacts.overlay.join(JOURNAL),
                &serde_json::to_vec(&manifest)?,
            )?;
            waku_base::fs_ext::sync_dir(&artifacts.overlay)?;
            write_new(&artifacts.overlay.join(FIXTURE), &fixture)?;
            write_new(&artifacts.overlay.join(ADAPTER), adapter)?;
            waku_base::fs_ext::sync_dir(&artifacts.overlay)?;
            Ok(())
        })();
        written.with_context(|| {
            format!(
                "Could not prepare QA artifacts at {}",
                artifacts.overlay.display()
            )
        })?;
        Ok(artifacts)
    }

    pub(super) fn fixture(&self) -> PathBuf {
        self.overlay.join(FIXTURE)
    }

    pub(super) fn adapter(&self) -> PathBuf {
        self.overlay.join(ADAPTER)
    }

    pub(super) fn cleanup(&self) -> Result<()> {
        clean(&self.overlay, &self.checkout, self.session, self.attempt)
            .with_context(|| format!("QA artifacts preserved at {}", self.overlay.display()))
    }

    pub(super) fn reconcile(storage: &Path, checkout: &QaCheckout, session: Uuid) -> Result<()> {
        let checkout = fs::canonicalize(&checkout.worktree.path)?;
        let (session_dir, _lock) = lock_session(storage, &checkout, session)?;
        reconcile_owned(&session_dir, &checkout, session)
    }
}

fn reconcile_owned(session_dir: &Path, checkout: &Path, session: Uuid) -> Result<()> {
    for entry in fs::read_dir(session_dir)? {
        let entry = entry?;
        let Ok(attempt) = Uuid::parse_str(&entry.file_name().to_string_lossy()) else {
            continue;
        };
        ensure!(
            entry.file_type()?.is_dir(),
            "Unexpected QA attempt path {}",
            entry.path().display()
        );
        let overlay = entry.path().join("overlay");
        clean(&overlay, checkout, session, attempt)
            .with_context(|| format!("QA artifacts preserved at {}", overlay.display()))?;
    }
    Ok(())
}

fn lock_session(storage: &Path, checkout: &Path, session: Uuid) -> Result<(PathBuf, File)> {
    ensure!(
        storage.is_absolute() && !storage.starts_with(checkout),
        "QA storage must be outside the checkout"
    );
    // Resolve existing ancestors before creating anything. An alias to the
    // checkout must not let setup modify the checkout itself.
    let existing = storage
        .ancestors()
        .find(|path| fs::symlink_metadata(path).is_ok())
        .context("QA storage has no existing ancestor")?;
    ensure!(
        !fs::canonicalize(existing)?.starts_with(checkout),
        "QA storage must be outside the checkout"
    );
    ensure!(
        !storage
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir)),
        "QA storage must not traverse parent directories"
    );
    waku_base::fs_ext::create_private_dir_all(storage)?;
    let storage = fs::canonicalize(storage)?;
    ensure!(
        !storage.starts_with(checkout),
        "QA storage must be outside the checkout"
    );
    let session_dir = storage.join(session.to_string());
    match fs::create_dir(&session_dir) {
        Ok(()) => waku_base::fs_ext::restrict_to_owner(&session_dir)?,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    ensure!(
        fs::symlink_metadata(&session_dir)?.is_dir(),
        "QA session storage is not a real directory"
    );
    let path = session_dir.join("owner.lock");
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .mode(0o600);
    }
    let lock = options.open(&path)?;
    ensure!(lock.metadata()?.is_file(), "Invalid QA session lock");
    lock.try_lock()
        .context("This QA session already has a managed target")?;
    Ok((session_dir, lock))
}

fn clean(overlay: &Path, checkout: &Path, session: Uuid, attempt: Uuid) -> Result<()> {
    match fs::symlink_metadata(overlay) {
        Ok(meta) => ensure!(meta.is_dir(), "QA overlay is no longer a directory"),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    }
    let mut entries = fs::read_dir(overlay)?;
    if entries.next().is_none() {
        fs::remove_dir(overlay)?;
        return Ok(());
    }
    let journal = overlay.join(JOURNAL);
    let manifest: Manifest = serde_json::from_slice(&read_small_file(&journal)?)?;
    ensure!(
        manifest.schema == 1
            && manifest.binding.session == session
            && manifest.binding.attempt == attempt
            && manifest.checkout == checkout,
        "QA artifact ownership changed"
    );
    for entry in fs::read_dir(overlay)? {
        let entry = entry?;
        ensure!(
            matches!(
                entry.file_name().to_str(),
                Some(JOURNAL | FIXTURE | ADAPTER)
            ),
            "Unexpected QA overlay file {}",
            entry.path().display()
        );
    }
    let mut removable = Vec::new();
    for (name, expected) in [
        (FIXTURE, manifest.fixture_hash),
        (ADAPTER, manifest.adapter_hash),
    ] {
        let path = overlay.join(name);
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                let actual: [u8; 32] = Sha256::digest(read_small_file(&path)?).into();
                ensure!(
                    actual == expected,
                    "QA artifact was modified: {}",
                    path.display()
                );
                removable.push(path);
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    for path in removable {
        fs::remove_file(path)?;
    }
    waku_base::fs_ext::sync_dir(overlay)?;
    fs::remove_file(journal)?;
    fs::remove_dir(overlay)?;
    Ok(())
}

fn read_small_file(path: &Path) -> Result<Vec<u8>> {
    use std::io::Read as _;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    ensure!(
        fs::symlink_metadata(path)?.is_file() && file.metadata()?.is_file(),
        "Invalid QA artifact file {}",
        path.display()
    );
    let mut contents = Vec::new();
    file.take(64 * 1024 + 1).read_to_end(&mut contents)?;
    ensure!(
        contents.len() <= 64 * 1024,
        "QA artifact exceeds its size limit"
    );
    Ok(contents)
}

fn write_new(path: &Path, contents: &[u8]) -> Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(contents)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod host_tests {
    use super::*;

    #[test]
    fn reconcile_preserves_modified_overlay_and_only_removes_owned_payloads() {
        let storage = std::env::temp_dir().join(format!("guided-qa-test-{}", Uuid::new_v4()));
        let checkout = storage.join("candidate");
        fs::create_dir_all(&checkout).unwrap();
        let storage_path = storage.join("controller");
        let binding = Binding {
            session: Uuid::new_v4(),
            attempt: Uuid::new_v4(),
            check: "pin".into(),
            check_version: 1,
            revision: "candidate".into(),
            target: Uuid::new_v4(),
            scenario: Some("atlas-pin".into()),
            scenario_version: 1,
            fixture: Uuid::new_v4(),
        };
        let checkout = serde_json::from_value::<QaCheckout>(serde_json::json!({
            "sessionId": binding.session,
            "baseBranch": "ready",
            "baseSha": "base",
            "qaBranch": "dev",
            "commit": {
                "sha": binding.revision, "short_sha": "c", "subject": "", "body": "",
                "author": "", "author_email": "", "authored_at": 0, "additions": 0, "deletions": 0
            },
            "worktree": {"path": checkout, "name": "qa"}
        }))
        .unwrap();
        let artifacts =
            Artifacts::create(&storage_path, &checkout, &binding, "ws://localhost", 1234).unwrap();
        let original = fs::read(artifacts.adapter()).unwrap();
        let fixture = artifacts.fixture();
        let adapter = artifacts.adapter();
        let output = artifacts.runtime.join("user.log");
        fs::write(&output, b"user data").unwrap();
        assert!(
            fs::read_dir(&checkout.worktree.path)
                .unwrap()
                .next()
                .is_none()
        );
        assert!(Artifacts::reconcile(&storage_path, &checkout, binding.session).is_err());
        fs::write(&adapter, b"user edit").unwrap();
        drop(artifacts);
        assert!(Artifacts::reconcile(&storage_path, &checkout, binding.session).is_err());
        assert!(fixture.exists());
        assert_eq!(fs::read(&adapter).unwrap(), b"user edit");
        // Simulate an interruption after one payload was already removed.
        fs::write(&adapter, original).unwrap();
        fs::remove_file(&fixture).unwrap();
        Artifacts::reconcile(&storage_path, &checkout, binding.session).unwrap();
        assert!(!adapter.exists());
        assert_eq!(fs::read(output).unwrap(), b"user data");
        fs::remove_dir_all(storage).unwrap();
    }
}
