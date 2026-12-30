//! Background-only adapter for a single explicit Guided QA attempt.
mod artifacts;
mod process;
mod transport;

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;
use waku_client::persistence::QaSessionRecord;
use waku_protocol::workspace::QaCheckout;
use waku_vcs::qa_checks::Check;

use artifacts::Artifacts;
use process::TargetProcess;
use transport::Target;

const ATLAS_SCENARIO: &str = "atlas-pin";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Binding {
    pub session: Uuid,
    pub attempt: Uuid,
    pub check: String,
    pub check_version: u64,
    pub revision: String,
    pub target: Uuid,
    pub scenario: Option<String>,
    pub scenario_version: u32,
    pub fixture: Uuid,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Placement {
    Anchored,
    Corner,
    QaWindow,
    Hidden,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Guide {
    pub instruction: String,
    pub question: String,
    pub anchor: Option<&'static str>,
}

impl Guide {
    fn for_check(check: &Check) -> Self {
        if check.scenario.as_deref() == Some(ATLAS_SCENARIO) {
            return Self {
                instruction: "Click Pin. Does Atlas move to the top of the sidebar?".into(),
                question: "Is Atlas at the top?".into(),
                anchor: Some("[data-qa-atlas-pin]"),
            };
        }
        Self {
            instruction: check.text.clone(),
            question: "Does it work as expected?".into(),
            anchor: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Readiness {
    Prepared,
    VerifiedManual,
}

/// Setup evidence only. The owner still needs a human verdict. A saved receipt
/// from a previous process lifetime is history and cannot authorize a new pass.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadyReceipt {
    pub id: Uuid,
    pub binding: Binding,
    pub mode: Readiness,
}

#[derive(Clone, Debug)]
pub enum Event {
    Ready(ReadyReceipt),
    Placement(Placement),
    ActionObserved,
    ReadinessUnavailable,
    TargetLost,
}

pub struct Execution {
    pub binding: Binding,
    pub guide: Guide,
    open_url: Option<url::Url>,
    pub log_path: PathBuf,
    checkout: QaCheckout,
    artifacts: Artifacts,
    process: Option<TargetProcess>,
    target: Option<Target>,
    manual: Option<ReadyReceipt>,
    retired: bool,
}

/// The controller owns this directory, separate from every QA Git checkout.
pub fn default_storage() -> PathBuf {
    waku_client::persistence::StateStore::default_path().with_file_name("guided-qa")
}

impl Execution {
    /// Call on a worker after a durable Start has reserved this attempt ID.
    /// An external endpoint has no managed profile or independently verified
    /// build identity and is blocked at this boundary.
    pub fn start(
        record: &QaSessionRecord,
        check: &Check,
        attempt: Uuid,
        storage: &Path,
    ) -> Result<Self> {
        ensure!(
            cfg!(unix),
            "Managed Guided QA targets are unavailable on this platform"
        );
        ensure!(
            record.config.server_url.trim().is_empty(),
            "External target isolation could not be verified. Configure a managed dev command."
        );
        ensure!(
            record.checkout.original_head.is_none()
                && record.checkout.session_id == Some(record.session_id),
            "Guided QA requires its own detached checkout"
        );
        waku_vcs::qa::unchanged(&record.checkout.worktree.path, &record.checkout)?;
        let binding = Binding {
            session: record.session_id,
            attempt,
            check: check.id.clone(),
            check_version: check.version,
            revision: record.checkout.commit.sha.clone(),
            target: Uuid::new_v4(),
            scenario: check.scenario.clone(),
            scenario_version: 1,
            fixture: Uuid::new_v4(),
        };
        let guide = Guide::for_check(check);
        let recipe = process::Recipe::from_config(&record.config)?;
        let target = binding
            .scenario
            .as_ref()
            .map(|_| Target::start(binding.clone(), guide.clone(), recipe.origin()))
            .transpose()?;
        let endpoint = target.as_ref().map(Target::url).unwrap_or_default();
        let artifacts =
            Artifacts::create(storage, &record.checkout, &binding, endpoint, recipe.port)?;
        let process = match TargetProcess::start(
            &record.checkout.worktree.path,
            &recipe,
            &artifacts,
            &binding,
            endpoint,
        ) {
            Ok(process) => process,
            Err(error) => {
                return match artifacts.cleanup() {
                    Ok(()) => Err(error),
                    Err(cleanup) => {
                        Err(error.context(format!("Guided QA cleanup also failed: {cleanup:#}")))
                    }
                };
            }
        };
        Ok(Self {
            binding,
            guide,
            open_url: recipe.url,
            log_path: artifacts.runtime.join("target.log"),
            checkout: record.checkout.clone(),
            artifacts,
            process: Some(process),
            target,
            manual: None,
            retired: false,
        })
    }

    /// Run on a worker. A listening socket only permits opening the route.
    /// Check readiness still comes from a verified receipt.
    pub fn wait_open_url(&mut self, timeout: Duration) -> Result<Option<url::Url>> {
        let Some(url) = self.open_url.clone() else {
            return Ok(None);
        };
        let port = url
            .port_or_known_default()
            .context("Missing QA target port")?;
        let start = std::time::Instant::now();
        loop {
            self.process
                .as_mut()
                .context("The QA target is closed")?
                .check_running()?;
            if std::net::TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
                Duration::from_millis(100),
            )
            .is_ok()
            {
                return Ok(Some(url));
            }
            ensure!(
                start.elapsed() < timeout,
                "The managed QA server never became reachable"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Nonblocking. Dispatch only while the owning session and attempt match.
    pub fn next_event(&mut self) -> Option<Event> {
        self.target.as_mut()?.next_event()
    }

    /// Called on a worker. A previous receipt, including a receipt from a
    /// different attempt with the same scenario name, cannot be reused.
    pub fn revalidate(&mut self, receipt: &ReadyReceipt) -> Result<()> {
        self.verify_running()?;
        ensure!(
            self.manual.as_ref() == Some(receipt)
                || self
                    .target
                    .as_ref()
                    .is_some_and(|target| target.is_current(receipt)),
            "Target readiness expired. Restart this check."
        );
        Ok(())
    }

    /// Explicit compatibility route. The reviewer reads the revision from
    /// their isolated target and confirms setup and visibility. There is no
    /// manual receipt for an unverified external endpoint or a known failure.
    pub fn verify_manual(
        &mut self,
        observed_revision: &str,
        isolated_state_visible: bool,
    ) -> Result<ReadyReceipt> {
        self.verify_running()?;
        ensure!(
            self.binding.scenario.is_none(),
            "This scenario requires a prepared readiness receipt"
        );
        ensure!(
            isolated_state_visible && observed_revision == self.binding.revision,
            "Confirm the isolated target and its full tested revision"
        );
        let receipt = self.manual.get_or_insert_with(|| ReadyReceipt {
            id: Uuid::new_v4(),
            binding: self.binding.clone(),
            mode: Readiness::VerifiedManual,
        });
        Ok(receipt.clone())
    }

    pub fn hide_guidance(&self) {
        if let Some(target) = &self.target {
            target.show_guidance(false);
        }
    }

    /// Revalidate before calling this, including on Undo. Targets that do
    /// not support overlays use the same instruction in the QA window.
    pub fn show_guidance(&self) {
        if let Some(target) = &self.target {
            target.show_guidance(true);
        }
    }

    fn verify_running(&mut self) -> Result<()> {
        ensure!(!self.retired, "The QA attempt is no longer active");
        self.process
            .as_mut()
            .context("The QA target is closed")?
            .check_running()?;
        waku_vcs::qa::unchanged(&self.checkout.worktree.path, &self.checkout)
    }

    /// Retire on pause, Later, refresh, handoff or close. For the Undo
    /// interval, hide guidance and retain the attempt until the pass settles.
    /// Call on a worker and persist any cleanup error separately.
    pub fn retire(&mut self) -> Result<()> {
        self.retired = true;
        self.target.take();
        if let Some(process) = &mut self.process {
            process.stop()?;
        }
        self.process.take();
        if let Err(error) = waku_vcs::qa::unchanged(&self.checkout.worktree.path, &self.checkout) {
            bail!(
                "Preserved the QA checkout at {}: {error:#}",
                self.checkout.worktree.path.display()
            );
        }
        self.artifacts.cleanup()
    }

    pub fn ready_timeout() -> Duration {
        transport::READY_TIMEOUT
    }
}

/// Call on a worker before resume or before removing a managed checkout.
/// An execution holds the same session lock until the window releases it.
pub fn reconcile(record: &QaSessionRecord, storage: &Path) -> Result<()> {
    waku_vcs::qa::unchanged(&record.checkout.worktree.path, &record.checkout)?;
    Artifacts::reconcile(storage, &record.checkout, record.session_id)
}
