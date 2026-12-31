//! Verified Guided QA delivery. Only a trusted daemon review handler may
//! authorize an operation. The workspace RPC carries no authority by itself.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;
use waku_exec::capture::OutputLimit;
use waku_git::{
    process,
    worktree::{git_common_dir, is_worktree_of},
};
pub use waku_protocol::guided_qa::RefObservation;
use waku_protocol::workspace::QaCheckout;

use crate::git_commit::{git_capture, git_optional_stdout, git_stdout, git_success};
use crate::qa_checks::{self, Branches, Check, head, notes};

const JOURNAL_VERSION: u8 = 1;
const CHECKOUT_SESSION: &str = "goddard-qa-session";

/// Values captured together for the results screen and bound by the review
/// store to its eligible review and the single human Promote action.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub repository: PathBuf,
    pub checkout: PathBuf,
    pub checkout_git_dir: PathBuf,
    pub session_id: Uuid,
    pub pending_branch: String,
    pub ready_branch: String,
    pub expected_ready: String,
    pub revision: String,
    pub manifest: String,
    pub destination: Destination,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Destination {
    Local,
    Origin {
        /// Fingerprint of the effective push URL. Raw URLs may contain secrets.
        endpoint: String,
        /// None means the reviewer authorized creation of the missing ref.
        expected_ready: Option<String>,
    },
}

/// A durable approval reference returned by the trusted review store. The
/// request payload must never be used as a source of either identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub reviewer_id: String,
    pub proof_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cleanup {
    AwaitingDelivery,
    Pending,
    NeedsAttention(String),
    Complete,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Receipt {
    pub operation_id: Uuid,
    pub candidate: Candidate,
    pub approval: Approval,
    pub local_ready: RefObservation,
    /// Only present for origin sync.
    pub origin_ready: Option<RefObservation>,
    pub verified: bool,
    pub problem: Option<String>,
    pub cleanup: Cleanup,
    #[serde(skip)]
    pub can_review_again: bool,
}

#[derive(Serialize, Deserialize)]
struct Operation {
    version: u8,
    receipt: Receipt,
    origin_attempted: bool,
    local_attempted: bool,
    origin_confirmed: bool,
    local_confirmed: bool,
    #[serde(default)]
    superseded: bool,
    // Missing on older journals. An attempted write without a durable rejection
    // stays unresolved, including a crash between sending it and recording the result.
    #[serde(default)]
    origin_rejected: bool,
    #[serde(default)]
    local_rejected: bool,
}

impl Operation {
    fn can_review_again(&self) -> bool {
        let delivered = RefObservation::At(self.receipt.candidate.revision.clone());
        !self.receipt.verified
            && (self.origin_attempted || self.local_attempted)
            && !self.origin_confirmed
            && !self.local_confirmed
            && (!self.origin_attempted || self.origin_rejected)
            && (!self.local_attempted || self.local_rejected)
            && self.receipt.origin_ready.as_ref() != Some(&delivered)
            && self.receipt.local_ready != delivered
    }

    fn receipt(&self) -> Receipt {
        let mut receipt = self.receipt.clone();
        receipt.can_review_again = self.can_review_again();
        receipt
    }
}

enum RefWrite {
    Accepted,
    Rejected(anyhow::Error),
}

/// Mark the newly created worktree in Git's admin directory, outside the
/// tested and shippable tree. Call this only after creating or recreating a
/// dedicated checkout at the saved revision through the trusted review handler.
pub fn mark_checkout(project: &Path, checkout: &Path, session_id: Uuid) -> Result<()> {
    let repo = repository(project)?;
    let checkout = dunce::canonicalize(checkout)?;
    let dir = checkout_git_dir(&repo, &checkout)?;
    let mut marker = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(dir.join(CHECKOUT_SESSION))?;
    marker.write_all(session_id.to_string().as_bytes())?;
    marker.sync_all()?;
    waku_base::fs_ext::sync_dir(&dir)?;
    Ok(())
}

/// Check that the saved session still owns this detached worktree.
pub fn verify_review_owner(project: &Path, checkout: &QaCheckout) -> Result<()> {
    let repo = repository(project)?;
    let path = dunce::canonicalize(&checkout.worktree.path)?;
    let git_dir = checkout_git_dir(&repo, &path)?;
    let session = checkout
        .session_id
        .context("QA session identity is missing")?;
    ensure!(
        fs::read_to_string(git_dir.join(CHECKOUT_SESSION))? == session.to_string(),
        "QA checkout belongs to a different session"
    );
    crate::qa::unchanged(&path, checkout)
}

/// Capture the destination and replay the exact note blobs used for review.
/// Appending pending commits or their notes leaves this manifest unchanged.
pub fn review_candidate(project: &Path, checkout: &QaCheckout) -> Result<(Candidate, Vec<Check>)> {
    let repo = repository(project)?;
    let _lock = repo.lock()?;
    ensure!(
        checkout.original_head.is_none() && checkout.original_branch.is_none(),
        "Borrowed QA checkouts are only eligible for recovery"
    );
    let path = dunce::canonicalize(&checkout.worktree.path)?;
    let mut candidate = Candidate {
        repository: repo.common.clone(),
        checkout_git_dir: checkout_git_dir(&repo, &path)?,
        checkout: path,
        session_id: checkout
            .session_id
            .context("QA session identity is missing")?,
        pending_branch: checkout.qa_branch.clone(),
        ready_branch: checkout.base_branch.clone(),
        expected_ready: checkout.base_sha.clone(),
        revision: checkout.commit.sha.clone(),
        manifest: String::new(),
        destination: Destination::Local,
    };
    let branches = validate_branches(&repo, &candidate)?;
    validate_checkout(&repo, &candidate)?;
    require_unoccupied_ready(&repo, &candidate)?;
    ensure!(
        local_ready(&repo, &candidate)? == RefObservation::At(candidate.expected_ready.clone()),
        "Local ready moved. Refresh the QA review"
    );
    if branches.sync {
        let remote = Origin::resolve(&repo)?;
        let observed = remote.ready(&repo, &candidate)?;
        ensure!(
            observed
                .as_deref()
                .is_none_or(|sha| sha == candidate.expected_ready),
            "Origin ready moved. Refresh the QA review"
        );
        candidate.destination = Destination::Origin {
            endpoint: remote.endpoint,
            expected_ready: observed,
        };
    }
    let manifest = read_manifest(&repo, &candidate)?;
    candidate.manifest = manifest.fingerprint;
    Ok((candidate, manifest.checks))
}

/// Start or resume the same operation. The handler owns a lock or equivalent
/// exclusion on review mutations until this returns. Its proof guard verifies
/// this operation ID and the entire candidate against a durable, eligible,
/// human-approved review, including target readiness and artifact provenance.
/// The journal directory must be daemon-owned. An existing journal never
/// authorizes a pending ref update by itself. The handler separately authorizes
/// access to historical receipts, which can be returned without a live proof.
pub fn deliver(
    project: &Path,
    journal_dir: &Path,
    operation_id: Uuid,
    candidate: &Candidate,
    authorize: impl FnOnce(Uuid, &Candidate) -> Result<Approval>,
) -> Result<Receipt> {
    let repo = repository(project)?;
    let _lock = repo.lock()?;
    ensure!(
        candidate.repository == repo.common,
        "QA repository identity changed"
    );
    ensure!(!operation_id.is_nil(), "Missing QA promotion operation ID");
    let path = journal_path(journal_dir, &repo, operation_id)?;
    let existing = load(&path, &repo, operation_id)?;
    if let Some(operation) = &existing {
        ensure!(
            !operation.superseded,
            "This QA authorization was superseded"
        );
        ensure!(
            operation.receipt.candidate == *candidate,
            "This promotion operation is bound to a different review"
        );
        if operation.receipt.verified {
            return Ok(operation.receipt.clone());
        }
    }
    let approval = authorize(operation_id, candidate)?;
    ensure!(
        !approval.proof_id.is_empty() && !approval.reviewer_id.is_empty(),
        "Missing human QA approval"
    );
    let mut operation = if let Some(operation) = existing {
        ensure!(
            approval == operation.receipt.approval,
            "QA approval changed. Review the results again"
        );
        operation
    } else {
        let operation = Operation {
            version: JOURNAL_VERSION,
            receipt: Receipt {
                operation_id,
                candidate: candidate.clone(),
                approval,
                local_ready: RefObservation::Unchecked,
                origin_ready: matches!(candidate.destination, Destination::Origin { .. })
                    .then_some(RefObservation::Unchecked),
                verified: false,
                problem: None,
                cleanup: Cleanup::AwaitingDelivery,
                can_review_again: false,
            },
            origin_attempted: false,
            local_attempted: false,
            origin_confirmed: false,
            local_confirmed: false,
            superseded: false,
            origin_rejected: false,
            local_rejected: false,
        };
        waku_base::fs_ext::create_private_dir_all(journal_dir)?;
        if let Some(parent) = journal_dir.parent() {
            waku_base::fs_ext::sync_dir(parent)?;
        }
        let folder = path.parent().context("QA journal has no directory")?;
        waku_base::fs_ext::create_private_dir_all(folder)?;
        waku_base::fs_ext::sync_dir(journal_dir)?;
        save(&path, &operation)?;
        operation
    };
    complete_delivery(&repo, &path, &mut operation)
}

pub fn receipt(project: &Path, journal_dir: &Path, operation_id: Uuid) -> Result<Option<Receipt>> {
    let repo = repository(project)?;
    Ok(load(
        &journal_path(journal_dir, &repo, operation_id)?,
        &repo,
        operation_id,
    )?
    .map(|operation| operation.receipt()))
}

/// Supersede an unstarted authorization or reconcile an already superseded one.
pub fn supersede_unstarted(project: &Path, journal_dir: &Path, operation_id: Uuid) -> Result<bool> {
    let repo = repository(project)?;
    let _lock = repo.lock()?;
    let path = journal_path(journal_dir, &repo, operation_id)?;
    let Some(mut operation) = load(&path, &repo, operation_id)? else {
        return Ok(true);
    };
    if operation.superseded {
        return Ok(true);
    }
    if operation.origin_attempted || operation.local_attempted || operation.receipt.verified {
        return Ok(false);
    }
    operation.superseded = true;
    save(&path, &operation)?;
    Ok(true)
}

/// Close a rejected authorization without writing or reversing any refs.
pub fn supersede_rejected(project: &Path, journal_dir: &Path, operation_id: Uuid) -> Result<()> {
    let repo = repository(project)?;
    let _lock = repo.lock()?;
    let path = journal_path(journal_dir, &repo, operation_id)?;
    let mut operation =
        load(&path, &repo, operation_id)?.context("QA promotion receipt missing")?;
    ensure!(
        operation.can_review_again(),
        "Delivery may have advanced a ref. Reconcile the recorded operation before refreshing"
    );
    operation.superseded = true;
    save(&path, &operation)
}

/// Retry cleanup after delivery. The handler must authorize receipt access
/// and use the callback to verify ownership, stop QA-only processes and
/// release only manifest-owned artifacts. Git removes the remaining checkout
/// only when its identity is intact and it contains no local files to keep.
pub fn retry_cleanup(
    project: &Path,
    journal_dir: &Path,
    operation_id: Uuid,
    release_owned_artifacts: impl FnOnce(&Candidate) -> Result<()>,
) -> Result<Receipt> {
    let repo = repository(project)?;
    let _lock = repo.lock()?;
    let path = journal_path(journal_dir, &repo, operation_id)?;
    let mut operation =
        load(&path, &repo, operation_id)?.context("QA promotion receipt missing")?;
    ensure!(operation.receipt.verified, "QA delivery is not verified");
    if operation.receipt.cleanup == Cleanup::Complete {
        return Ok(operation.receipt);
    }
    let candidate = &operation.receipt.candidate;
    let cleanup = (|| -> Result<()> {
        match fs::symlink_metadata(&candidate.checkout) {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                ensure!(
                    !candidate.checkout_git_dir.try_exists()?,
                    "QA checkout is missing but still registered. Inspect before removing it"
                );
                release_owned_artifacts(candidate)?;
                return Ok(());
            }
            Err(error) => return Err(error.into()),
            Ok(_) => validate_checkout_identity(&repo, candidate)?,
        }
        release_owned_artifacts(candidate)?;
        validate_checkout(&repo, candidate)?;
        ensure!(
            git_stdout(
                &candidate.checkout,
                &[
                    "status",
                    "--porcelain",
                    "--untracked-files=all",
                    "--ignore-submodules=none",
                    "--ignored=matching"
                ],
            )?
            .is_empty(),
            "QA checkout has local files. Inspect them before retrying cleanup"
        );
        waku_git::worktree::remove(&candidate.checkout, false)
    })();
    operation.receipt.cleanup = match cleanup {
        Ok(()) => Cleanup::Complete,
        Err(error) => Cleanup::NeedsAttention(error.to_string()),
    };
    save(&path, &operation)?;
    Ok(operation.receipt)
}

fn complete_delivery(repo: &Repository, path: &Path, operation: &mut Operation) -> Result<Receipt> {
    operation.receipt.problem = advance(repo, path, operation)
        .err()
        .map(|error| error.to_string());
    save(path, operation)?;
    Ok(operation.receipt())
}

fn advance(repo: &Repository, path: &Path, operation: &mut Operation) -> Result<()> {
    let candidate = operation.receipt.candidate.clone();
    let branches = validate_branches(repo, &candidate)?;
    let remote = match &candidate.destination {
        Destination::Local => {
            ensure!(!branches.sync, "QA sync changed. Review the results again");
            None
        }
        Destination::Origin { endpoint, .. } => {
            ensure!(branches.sync, "QA sync changed. Review the results again");
            let remote = Origin::resolve(repo)?;
            ensure!(
                *endpoint == remote.endpoint,
                "Origin changed. Review the results again"
            );
            Some(remote)
        }
    };

    let ready = head(&candidate.ready_branch);
    let base = RefObservation::At(candidate.expected_ready.clone());
    let delivered = RefObservation::At(candidate.revision.clone());
    let local = local_ready(repo, &candidate)?;
    operation.receipt.local_ready = local.clone();
    if let Some(remote) = &remote {
        operation.receipt.origin_ready = Some(RefObservation::Unchecked);
        let observed = remote.ready(repo, &candidate)?;
        operation.receipt.origin_ready = Some(observation(observed));
    }
    ensure!(
        (local == base && !operation.local_confirmed)
            || (local == delivered && operation.local_attempted),
        "Local ready moved. Review the results again"
    );
    if let Destination::Origin { expected_ready, .. } = &candidate.destination {
        let before = observation(expected_ready.clone());
        let observed = operation.receipt.origin_ready.as_ref();
        ensure!(
            observed == Some(&before)
                || (observed == Some(&delivered) && operation.origin_attempted),
            "Origin ready moved. Review the results again"
        );
        ensure!(
            (!operation.origin_confirmed && !operation.local_attempted)
                || observed == Some(&delivered),
            "Origin ready changed after delivery to origin. Review the results again"
        );
    }
    if let (Some(remote), Destination::Origin { expected_ready, .. }) =
        (&remote, &candidate.destination)
        && operation.receipt.origin_ready.as_ref() != Some(&delivered)
    {
        validate_checkout(repo, &candidate)?;
        require_unoccupied_ready(repo, &candidate)?;
        ensure!(
            read_manifest(repo, &candidate)?.fingerprint == candidate.manifest,
            "QA checklist changed. Review the results again"
        );
        ensure!(
            local_ready(repo, &candidate)? == base,
            "Local ready moved. Review the results again"
        );
        pending_tip(repo, &candidate)?;
        let previous_uncertain = operation.origin_attempted && !operation.origin_rejected;
        operation.origin_attempted = true;
        operation.origin_rejected = false;
        operation.receipt.origin_ready = Some(RefObservation::Unchecked);
        save(path, operation)?;
        let push = remote.push(repo, &ready, expected_ready.as_deref(), &candidate.revision);
        let observed = remote.ready(repo, &candidate);
        if let Ok(observed) = observed {
            operation.receipt.origin_ready = Some(observation(observed));
        }
        if operation.receipt.origin_ready.as_ref() != Some(&delivered) {
            match push? {
                RefWrite::Rejected(error) => {
                    operation.origin_rejected = !previous_uncertain;
                    return Err(error);
                }
                RefWrite::Accepted => {
                    bail!("Could not verify origin ready. Check promotion status before retrying");
                }
            }
        }
    }

    if operation.receipt.origin_ready.as_ref() == Some(&delivered) {
        operation.origin_confirmed = true;
        save(path, operation)?;
    }
    if local == delivered && !operation.local_confirmed {
        operation.local_confirmed = true;
        save(path, operation)?;
    }

    if local != delivered {
        // Recheck after network work before touching the local ref.
        let configured = validate_branches(repo, &candidate)?;
        ensure!(
            configured.sync == remote.is_some(),
            "QA sync changed. Review the results again"
        );
        if let Some(remote) = &remote {
            ensure!(
                Origin::resolve(repo)?.endpoint == remote.endpoint,
                "Origin changed. Review the results again"
            );
        }
        validate_checkout(repo, &candidate)?;
        let manifest = read_manifest(repo, &candidate)?;
        ensure!(
            manifest.fingerprint == candidate.manifest,
            "QA checklist changed. Review the results again"
        );
        let pending = pending_tip(repo, &candidate)?;
        require_unoccupied_ready(repo, &candidate)?;
        let previous_uncertain = operation.local_attempted && !operation.local_rejected;
        operation.local_attempted = true;
        operation.local_rejected = false;
        operation.receipt.local_ready = RefObservation::Unchecked;
        save(path, operation)?;
        let update = update_local(repo, &candidate, &pending, &manifest.tip);
        operation.receipt.local_ready = local_ready(repo, &candidate)?;
        operation.local_confirmed = operation.receipt.local_ready == delivered;
        if matches!(&update, Ok(RefWrite::Rejected(_))) {
            operation.local_rejected = !previous_uncertain;
        }
        save(path, operation)?;
        if operation.receipt.local_ready != delivered {
            if let RefWrite::Rejected(error) =
                update.context("Local ready could not be updated. Check its current tip")?
            {
                return Err(error);
            }
            bail!("Could not verify local ready");
        }
    }
    if let Some(remote) = &remote {
        operation.receipt.origin_ready = Some(RefObservation::Unchecked);
        operation.receipt.origin_ready = Some(observation(remote.ready(repo, &candidate)?));
        ensure!(
            operation.receipt.origin_ready.as_ref() == Some(&delivered),
            "Origin ready changed before verification. Review the results again"
        );
    }
    operation.receipt.local_ready = local_ready(repo, &candidate)?;
    ensure!(
        operation.receipt.local_ready == delivered,
        "Local ready changed before verification"
    );
    operation.receipt.verified = true;
    operation.receipt.cleanup = Cleanup::Pending;
    Ok(())
}

struct Repository {
    common: PathBuf,
    cwd: PathBuf,
}

fn repository(project: &Path) -> Result<Repository> {
    let common = git_common_dir(project).context("QA repository is unavailable")?;
    let worktrees = git_stdout(project, &["worktree", "list", "--porcelain", "-z"])?;
    let primary = worktrees
        .split('\0')
        .next()
        .and_then(|entry| entry.strip_prefix("worktree "))
        .context("QA repository has no primary checkout")?;
    let cwd = dunce::canonicalize(primary)?;
    ensure!(
        git_common_dir(&cwd).as_ref() == Some(&common),
        "QA primary checkout is unavailable"
    );
    Ok(Repository { common, cwd })
}

impl Repository {
    fn lock(&self) -> Result<File> {
        lock_common_dir(&self.common)
    }
}

pub(crate) fn lock_repository(project: &Path) -> Result<File> {
    let common = git_common_dir(project).context("QA repository is unavailable")?;
    lock_common_dir(&common)
}

fn lock_common_dir(common: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(common.join("goddard-qa-promotion.lock"))?;
    file.try_lock()
        .context("Another QA operation is active for this repository")?;
    Ok(file)
}

fn checkout_git_dir(repo: &Repository, checkout: &Path) -> Result<PathBuf> {
    ensure!(
        is_worktree_of(&repo.cwd, checkout),
        "QA checkout belongs to a different repository"
    );
    let git_dir = git_stdout(checkout, &["rev-parse", "--absolute-git-dir"])?;
    let root = git_stdout(checkout, &["rev-parse", "--show-toplevel"])?;
    ensure!(
        checkout.starts_with(dunce::canonicalize(root)?),
        "QA checkout is outside its worktree"
    );
    Ok(dunce::canonicalize(git_dir)?)
}

fn validate_checkout_identity(repo: &Repository, candidate: &Candidate) -> Result<()> {
    ensure!(
        dunce::canonicalize(&candidate.checkout)? == candidate.checkout
            && checkout_git_dir(repo, &candidate.checkout)? == candidate.checkout_git_dir,
        "QA checkout identity changed"
    );
    let marker = fs::read_to_string(candidate.checkout_git_dir.join(CHECKOUT_SESSION))
        .context("QA checkout ownership is missing. Start a fresh managed QA checkout")?;
    ensure!(
        marker == candidate.session_id.to_string(),
        "QA checkout belongs to a different session"
    );
    ensure!(
        git_optional_stdout(&candidate.checkout, &["symbolic-ref", "--quiet", "HEAD"])?.is_none()
            && git_stdout(&candidate.checkout, &["rev-parse", "--verify", "HEAD"])?
                == candidate.revision,
        "QA checkout no longer holds the detached reviewed revision"
    );
    Ok(())
}

fn validate_checkout(repo: &Repository, candidate: &Candidate) -> Result<()> {
    validate_checkout_identity(repo, candidate)?;
    ensure!(
        git_stdout(
            &candidate.checkout,
            &[
                "status",
                "--porcelain",
                "--untracked-files=all",
                "--ignore-submodules=none"
            ]
        )?
        .is_empty(),
        "QA checkout has local changes. Preserve them and review a clean candidate"
    );
    let entries = git_stdout(&candidate.checkout, &["ls-files", "-vz"])?;
    ensure!(
        entries
            .split('\0')
            .filter_map(|entry| entry.as_bytes().first())
            .all(|flag| *flag != b'S' && !flag.is_ascii_lowercase()),
        "QA checkout has tracked files excluded from status. Review a complete checkout"
    );
    Ok(())
}

fn validate_branches(repo: &Repository, candidate: &Candidate) -> Result<Branches> {
    let branches = qa_checks::configured(&repo.cwd)?.context("QA configuration is missing")?;
    ensure!(
        branches.pending == candidate.pending_branch && branches.ready == candidate.ready_branch,
        "QA configuration changed. Review the results again"
    );
    ensure!(
        candidate.expected_ready != candidate.revision,
        "The candidate has no pending commits"
    );
    for oid in [&candidate.expected_ready, &candidate.revision] {
        ensure!(is_oid(oid), "QA review requires full commit IDs");
        ensure!(
            git_stdout(
                &repo.cwd,
                &[
                    "--no-replace-objects",
                    "rev-parse",
                    "--verify",
                    &format!("{oid}^{{commit}}")
                ]
            )? == *oid,
            "QA review references an invalid commit"
        );
    }
    ensure!(
        !repo.common.join("info/grafts").try_exists()?,
        "QA promotion requires ungrafted Git history"
    );
    git_success(
        &repo.cwd,
        &[
            "--no-replace-objects",
            "merge-base",
            "--is-ancestor",
            &candidate.expected_ready,
            &candidate.revision,
        ],
    )
    .context("The reviewed revision does not build on the expected ready tip")?;
    pending_tip(repo, candidate)?;
    let configured_default = git_optional_stdout(
        &repo.cwd,
        &["config", "--local", "--get", "goddard.qaDefaultBranch"],
    )?;
    let default = git_optional_stdout(
        &repo.cwd,
        &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
    )?;
    ensure!(
        !matches!(branches.ready.as_str(), "main" | "master")
            && default.as_deref() != Some(&format!("refs/remotes/origin/{}", branches.ready))
            && configured_default.as_deref() != Some(&branches.ready),
        "Cannot promote to the default branch"
    );
    if !branches.sync && default.is_none() && configured_default.is_none() {
        ensure!(
            super::qa::remote_default(&repo.cwd)
                .context("Could not verify the default branch for this older QA configuration")?
                != branches.ready,
            "Cannot promote to the default branch"
        );
    }
    Ok(branches)
}

fn pending_tip(repo: &Repository, candidate: &Candidate) -> Result<String> {
    let pending = head(&candidate.pending_branch);
    let tip = git_stdout(&repo.cwd, &["show-ref", "--verify", "--hash", &pending])
        .context("Pending branch is missing")?;
    git_success(
        &repo.cwd,
        &[
            "--no-replace-objects",
            "merge-base",
            "--is-ancestor",
            &candidate.revision,
            &tip,
        ],
    )
    .context("Pending no longer contains the reviewed revision")?;
    Ok(tip)
}

fn update_local(
    repo: &Repository,
    candidate: &Candidate,
    pending: &str,
    notes_tip: &str,
) -> Result<RefWrite> {
    // Git locks all three refs while checking the expected values, so a
    // competing pending or notes update can never silently invalidate the CAS.
    let commands = format!(
        "start\nverify {} {pending}\nverify {} {notes_tip}\nupdate {} {} {}\nprepare\ncommit\n",
        head(&candidate.pending_branch),
        notes(&candidate.pending_branch),
        head(&candidate.ready_branch),
        candidate.revision,
        candidate.expected_ready,
    );
    let mut command = crate::command_env::search_path_command("git");
    command
        .args([
            "-c",
            "core.fsync=reference",
            "-c",
            "core.fsyncMethod=fsync",
            "update-ref",
            "--stdin",
            "--no-deref",
            "-m",
            "Verified Guided QA promotion",
        ])
        .current_dir(&repo.cwd);
    let output = process::output(
        &mut command,
        Instant::now() + process::MUTATION_TIMEOUT,
        OutputLimit::Prefix(process::MAX_DIAGNOSTIC_BYTES),
        Some(commands.as_bytes()),
    )?;
    if output.status.success() {
        return Ok(RefWrite::Accepted);
    }
    // A normal exit before prepare completes proves the transaction never
    // reached commit. An interrupted process or a failed commit is ambiguous.
    let stdout = String::from_utf8_lossy(&output.stdout);
    if output.status.code().is_some()
        && stdout.lines().any(|line| line == "start: ok")
        && !stdout.lines().any(|line| line == "prepare: ok")
    {
        return Ok(RefWrite::Rejected(anyhow::anyhow!(
            "Git declined the local ready ref transaction"
        )));
    }
    bail!("Local ready write outcome is unknown. Check promotion status")
}

fn require_unoccupied_ready(repo: &Repository, candidate: &Candidate) -> Result<()> {
    let line = format!("branch {}", head(&candidate.ready_branch));
    let worktrees = git_stdout(&repo.cwd, &["worktree", "list", "--porcelain", "-z"])?;
    let mut worktree = "";
    for entry in worktrees.split('\0') {
        if let Some(path) = entry.strip_prefix("worktree ") {
            worktree = path;
        } else if entry == line {
            bail!("Ready is checked out at {worktree}. Release that branch and retry");
        }
    }
    Ok(())
}

fn local_ready(repo: &Repository, candidate: &Candidate) -> Result<RefObservation> {
    let ready = head(&candidate.ready_branch);
    ensure!(
        git_optional_stdout(&repo.cwd, &["symbolic-ref", "--quiet", &ready])?.is_none(),
        "Local ready must be a direct branch ref"
    );
    Ok(observation(git_optional_stdout(
        &repo.cwd,
        &["show-ref", "--verify", "--hash", &ready],
    )?))
}

fn observation(value: Option<String>) -> RefObservation {
    value.map_or(RefObservation::Missing, RefObservation::At)
}

fn is_oid(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn fingerprint(data: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(data))
}

struct Manifest {
    tip: String,
    fingerprint: String,
    checks: Vec<Check>,
}

fn read_manifest(repo: &Repository, candidate: &Candidate) -> Result<Manifest> {
    let cwd = &repo.cwd;
    let range = format!("{}..{}", candidate.expected_ready, candidate.revision);
    let history = git_stdout(
        cwd,
        &[
            "--no-replace-objects",
            "rev-list",
            "--reverse",
            "--first-parent",
            &range,
        ],
    )?;
    ensure!(!history.is_empty(), "QA review range is empty");
    let source = notes(&candidate.pending_branch);
    let tip = git_stdout(cwd, &["show-ref", "--verify", "--hash", &source])
        .context("QA notes are missing. Sync the notes before review")?;
    let tree = git_stdout(cwd, &["--no-replace-objects", "ls-tree", "-rz", &tip])?;
    let mut blobs = HashMap::new();
    for entry in tree.split('\0').filter(|entry| !entry.is_empty()) {
        let (metadata, path) = entry.split_once('\t').context("Invalid QA notes tree")?;
        let target = path.replace('/', "");
        if let Some(blob) = metadata.strip_prefix("100644 blob ")
            && is_oid(&target)
        {
            ensure!(
                blobs.insert(target, blob).is_none(),
                "Ambiguous QA note path"
            );
        }
    }
    let mut binding = Vec::new();
    let mut checks = Vec::new();
    for sha in history.lines() {
        let blob = blobs
            .get(sha)
            .with_context(|| format!("Missing QA note for {sha}"))?;
        let mut git = crate::command_env::search_path_command("git");
        git.current_dir(cwd)
            .args(["--no-replace-objects", "cat-file", "blob", blob]);
        let data = process::read(&mut git)?;
        ensure!(data.status.success(), "Could not read QA note for {sha}");
        let data = std::str::from_utf8(&data.stdout).context("QA note is malformed")?;
        qa_checks::apply_note(&mut checks, sha, data)?;
        binding.push((sha, blob));
    }
    Ok(Manifest {
        tip,
        fingerprint: fingerprint(serde_json::to_vec(&binding)?),
        checks,
    })
}

struct Origin {
    endpoint: String,
    alias: String,
    url: String,
}

fn single_url(
    repo: &Repository,
    args: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>,
) -> Result<String> {
    let mut git = crate::command_env::search_path_command("git");
    git.current_dir(&repo.cwd).args(args);
    let output = process::read(&mut git)
        .map_err(|_| anyhow::anyhow!("Origin push destination is unavailable"))?;
    ensure!(
        output.status.success(),
        "Origin push destination is unavailable"
    );
    let url = std::str::from_utf8(&output.stdout)
        .ok()
        .and_then(|value| value.strip_suffix('\n'))
        .filter(|value| !value.is_empty() && !value.contains(['\r', '\n']))
        .context("QA promotion requires one unambiguous origin push destination")?;
    Ok(url.to_owned())
}

impl Origin {
    fn resolve(repo: &Repository) -> Result<Self> {
        let url = single_url(repo, ["remote", "get-url", "--push", "--all", "origin"])?;
        let remote = Self {
            endpoint: fingerprint(&url),
            alias: format!("goddard-qa-{}", Uuid::new_v4()),
            url,
        };
        // Git recognizes command-scoped remotes for transport, but
        // `git remote get-url` requires a persisted remote. Check normal URL
        // rewriting here. The explicit alias pushurl disables pushInsteadOf.
        let actual = single_url(
            repo,
            remote.args(&["ls-remote", "--get-url", &remote.alias]),
        )
        .map_err(|_| anyhow::anyhow!("Could not pin the origin push destination"))?;
        ensure!(
            actual == remote.url,
            "Origin URL rewriting changed the approved destination"
        );
        Ok(remote)
    }

    fn args(&self, args: &[&str]) -> Vec<String> {
        let mut command = vec![
            "--no-replace-objects".into(),
            "-c".into(),
            format!("remote.{}.url={}", self.alias, self.url),
            "-c".into(),
            format!("remote.{}.pushurl={}", self.alias, self.url),
        ];
        command.extend(args.iter().map(|arg| (*arg).into()));
        command
    }

    fn query(&self, repo: &Repository, args: &[&str]) -> Result<String> {
        let args = self.args(args);
        git_stdout(
            &repo.cwd,
            &args.iter().map(String::as_str).collect::<Vec<_>>(),
        )
    }

    fn ready(&self, repo: &Repository, candidate: &Candidate) -> Result<Option<String>> {
        let ready = head(&candidate.ready_branch);
        let out = self
            .query(
                repo,
                &["ls-remote", "--symref", &self.alias, "HEAD", &ready],
            )
            .map_err(|_| {
                anyhow::anyhow!("Cannot verify origin ready. Check the connection and permissions")
            })?;
        let mut default = None;
        let mut tip = None;
        for line in out.lines() {
            if let Some(branch) = line
                .strip_prefix("ref: ")
                .and_then(|line| line.strip_suffix("\tHEAD"))
            {
                default = Some(branch);
            } else if let Some(value) = line.strip_suffix(&format!("\t{ready}")) {
                ensure!(
                    is_oid(value) && tip.is_none(),
                    "Origin ready must be a direct branch ref"
                );
                tip = Some(value.to_owned());
            }
        }
        ensure!(
            default.is_some(),
            "Origin does not advertise its default branch"
        );
        ensure!(
            default != Some(ready.as_str()),
            "Cannot promote to the default branch on origin"
        );
        Ok(tip)
    }

    fn push(
        &self,
        repo: &Repository,
        ready: &str,
        base: Option<&str>,
        revision: &str,
    ) -> Result<RefWrite> {
        let args = self.args(&[
            "push",
            "--porcelain",
            "--no-follow-tags",
            "--recurse-submodules=no",
            &format!("--force-with-lease={ready}:{}", base.unwrap_or("")),
            &self.alias,
            &format!("{revision}:{ready}"),
        ]);
        let output = git_capture(
            &repo.cwd,
            &args.iter().map(String::as_str).collect::<Vec<_>>(),
        )
        .map_err(|_| anyhow::anyhow!("Origin push outcome is unknown. Check promotion status"))?;
        if !output.status.success() {
            let status = String::from_utf8_lossy(&output.stdout);
            let detail = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
            // Only an explicit porcelain rejection for the authorized ref
            // proves no update. Transport errors can arrive after a write.
            if let Some(reason) = status.lines().find_map(|row| {
                let (_, reason) = row
                    .strip_prefix("!\t")?
                    .split_once(&format!(":{ready}\t"))?;
                (reason.starts_with("[rejected] ") || reason.starts_with("[remote rejected] "))
                    .then_some(reason)
            }) {
                let message = if reason.contains("(stale info)") {
                    "Origin ready moved. Review the results again"
                } else if reason.contains("hook declined)") {
                    "A Git hook rejected delivery to origin ready"
                } else if reason.contains("(branch is currently checked out)") {
                    "Origin ready is checked out on the remote"
                } else {
                    "Git rejected delivery to origin ready"
                };
                return Ok(RefWrite::Rejected(anyhow::anyhow!(message)));
            }
            if [
                "permission denied",
                "authentication failed",
                "not authorized",
                "access denied",
                "returned error: 401",
                "returned error: 403",
            ]
            .iter()
            .any(|message| detail.contains(message))
            {
                bail!("Permission denied when pushing to origin ready");
            }
            bail!("Origin push failed. Check the connection and promotion status before retrying");
        }
        Ok(RefWrite::Accepted)
    }
}

fn journal_path(directory: &Path, repo: &Repository, operation_id: Uuid) -> Result<PathBuf> {
    let repository = fingerprint(serde_json::to_vec(&repo.common)?);
    Ok(directory
        .join(repository)
        .join(format!("{operation_id}.json")))
}

fn load(path: &Path, repo: &Repository, operation_id: Uuid) -> Result<Option<Operation>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let operation: Operation =
        serde_json::from_slice(&bytes).context("Could not read QA promotion journal")?;
    ensure!(
        operation.version == JOURNAL_VERSION,
        "Unsupported QA promotion journal version"
    );
    ensure!(
        operation.receipt.operation_id == operation_id
            && operation.receipt.candidate.repository == repo.common,
        "QA promotion journal belongs to a different operation or repository"
    );
    Ok(Some(operation))
}

fn save(path: &Path, operation: &Operation) -> Result<()> {
    let directory = path
        .parent()
        .context("QA promotion journal directory is missing")?;
    let temporary = directory.join(format!(".{}.tmp", Uuid::new_v4()));
    let result = (|| -> Result<()> {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)?;
        file.write_all(&serde_json::to_vec(operation)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)?;
        waku_base::fs_ext::sync_dir(directory)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result.context("Could not persist QA promotion status")
}
