use super::*;

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use waku_git::git_commit::{git_optional_stdout, git_stdout, git_success};

/// Authored metadata for the exact replayed note version. Legacy checks use
/// manual setup or the note's scenario, with unknown verification scope.
#[derive(Default)]
pub struct CheckMetadata {
    pub title: Option<String>,
    pub setup: Option<CheckSetup>,
    pub prerequisites: Vec<String>,
    pub verification_paths: Option<Vec<String>>,
}

/// A verified, replayed snapshot. Construct on a Git worker after quiescing the
/// old target. The private fields prevent callers from supplying a bare zero
/// check count or constructing transfer evidence from a GUI assertion.
pub struct PreparedReview {
    pub(super) candidate: Candidate,
    pub(super) checks: Vec<CheckDefinition>,
    pub(super) changed: Option<ChangedPaths>,
}

pub(super) struct ChangedPaths {
    pub from: String,
    pub paths: HashSet<PathBuf>,
}

impl PreparedReview {
    /// Capture the exact single effective origin push destination without
    /// persisting a URL that may contain credentials.
    pub fn origin_destination(project: &Path) -> anyhow::Result<Destination> {
        let urls = git_stdout(project, &["remote", "get-url", "--push", "--all", "origin"])
            .map_err(|_| anyhow::anyhow!("QA origin push destination is unavailable"))?;
        ensure!(
            !urls.is_empty() && urls.lines().count() == 1,
            "QA requires one origin push destination"
        );
        Ok(Destination::Origin {
            remote_identity: format!("{:x}", Sha256::digest(urls.as_bytes())),
        })
    }

    pub fn candidate(&self) -> &Candidate {
        &self.candidate
    }

    /// Include the target configuration so a different launch recipe cannot
    /// inherit eligibility from the previously tested environment.
    pub fn bind_launch(
        mut self,
        config: &waku_protocol::workspace::QaConfig,
    ) -> anyhow::Result<Self> {
        let launch = format!("{:x}", Sha256::digest(serde_json::to_vec(config)?));
        self.candidate.manifest_fingerprint = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(
                &self.candidate.manifest_fingerprint,
                &launch,
            ))?)
        );
        self.candidate.launch_fingerprint = Some(launch);
        Ok(self)
    }

    /// Bridge the existing isolated QA checkout to a Guided QA manifest.
    pub fn from_checkout(
        project: &Path,
        checkout: &waku_protocol::workspace::QaCheckout,
        metadata: HashMap<CheckKey, CheckMetadata>,
        previous: Option<&Candidate>,
    ) -> anyhow::Result<Self> {
        ensure!(
            checkout.session_id.is_some()
                && checkout.original_head.is_none()
                && checkout.original_branch.is_none(),
            "Recover the borrowed QA checkout before starting Guided QA"
        );
        let configuration = waku_vcs::qa_checks::configured(project)?
            .context("Configure QA branches before preparing a review")?;
        let destination = if configuration.sync {
            Self::origin_destination(project)?
        } else {
            Destination::Local
        };
        Self::replay(
            project,
            &checkout.worktree.path,
            Revision {
                ready_base: checkout.base_sha.clone(),
                candidate_sha: checkout.commit.sha.clone(),
                pending_branch: checkout.qa_branch.clone(),
                ready_branch: checkout.base_branch.clone(),
                destination,
            },
            metadata,
            previous,
        )
    }

    /// `revision` comes from QA's existing checkout and destination configuration.
    /// Give `previous` only during refresh. Omitted/unverifiable path evidence
    /// reopens old passes.
    pub fn replay(
        project: &Path,
        checkout: &Path,
        revision: Revision,
        mut metadata: HashMap<CheckKey, CheckMetadata>,
        previous: Option<&Candidate>,
    ) -> anyhow::Result<Self> {
        let branches = waku_vcs::qa_checks::configured(project)?
            .context("Configure QA branches before preparing a review")?;
        ensure!(
            branches.pending == revision.pending_branch
                && branches.ready == revision.ready_branch
                && branches.sync == matches!(revision.destination, Destination::Origin { .. }),
            "QA destination changed"
        );
        if matches!(revision.destination, Destination::Origin { .. }) {
            ensure!(
                revision.destination == Self::origin_destination(project)?,
                "QA origin destination changed"
            );
        }
        ensure!(
            is_oid(&revision.ready_base) && is_oid(&revision.candidate_sha),
            "Guided QA requires full revision identities"
        );
        ensure!(
            revision.ready_base != revision.candidate_sha,
            "There are no commits waiting for QA"
        );
        let ready = format!("refs/heads/{}", revision.ready_branch);
        let pending = format!("refs/heads/{}", revision.pending_branch);
        let notes = format!("refs/notes/goddard/checks/{}", revision.pending_branch);
        ensure!(
            git_stdout(project, &["rev-parse", &ready])?.trim() == revision.ready_base,
            "QA ready branch moved"
        );
        git_success(
            project,
            &[
                "merge-base",
                "--is-ancestor",
                &revision.ready_base,
                &revision.candidate_sha,
            ],
        )?;
        git_success(
            project,
            &[
                "merge-base",
                "--is-ancestor",
                &revision.candidate_sha,
                &pending,
            ],
        )?;

        let checkout = dunce::canonicalize(checkout)?;
        verify_checkout(project, &checkout, &revision.candidate_sha)?;
        let notes_tip = git_optional_stdout(project, &["rev-parse", "--verify", &notes])?;
        let checks = waku_vcs::qa_checks::replay(
            project,
            &revision.pending_branch,
            &revision.ready_base,
            &revision.candidate_sha,
        )?
        .into_iter()
        .map(|check| {
            let key = CheckKey {
                id: check.id,
                version: check.version,
            };
            let meta = metadata.remove(&key).unwrap_or_default();
            let setup = meta.setup.unwrap_or_else(|| match check.scenario {
                Some(name) => CheckSetup::Scenario {
                    name,
                    version: None,
                    manual_fallback: false,
                },
                None => CheckSetup::Manual,
            });
            CheckDefinition {
                key,
                group: check.group,
                title: meta
                    .title
                    .or(check.title)
                    .unwrap_or_else(|| check.text.clone()),
                expected_outcome: check.text,
                setup,
                linked_commits: check.commits,
                prerequisites: if meta.prerequisites.is_empty() {
                    check.prerequisites
                } else {
                    meta.prerequisites
                },
                verification_paths: meta.verification_paths.or(check.verification_paths),
            }
        })
        .collect::<Vec<_>>();
        ensure!(
            metadata.is_empty(),
            "Guided QA metadata references an unknown check version"
        );
        ensure!(
            notes_tip == git_optional_stdout(project, &["rev-parse", "--verify", &notes])?
                && git_stdout(project, &["rev-parse", &ready])?.trim() == revision.ready_base,
            "QA notes or ready branch changed during replay"
        );
        let changed = previous
            .filter(|previous| same_batch(&previous.revision, &revision))
            .and_then(|previous| {
                changed_paths(
                    project,
                    &previous.revision.candidate_sha,
                    &revision.candidate_sha,
                )
                .ok()
            });
        Self::new(revision, checkout, checks, changed)
    }

    pub(super) fn new(
        revision: Revision,
        checkout: PathBuf,
        checks: Vec<CheckDefinition>,
        changed: Option<ChangedPaths>,
    ) -> anyhow::Result<Self> {
        validate_checks(&checks)?;
        let manifest_fingerprint = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(1, &revision, &checks))?)
        );
        Ok(Self {
            candidate: Candidate {
                id: Uuid::new_v4(),
                revision,
                manifest_fingerprint,
                launch_fingerprint: None,
                checkout,
            },
            checks,
            changed,
        })
    }
}

fn is_oid(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|ch| ch.is_ascii_hexdigit())
}

fn verify_checkout(project: &Path, checkout: &Path, sha: &str) -> anyhow::Result<()> {
    let top = git_stdout(checkout, &["rev-parse", "--show-toplevel"])?;
    let top = dunce::canonicalize(top.trim())?;
    let project_top = git_stdout(project, &["rev-parse", "--show-toplevel"])?;
    let project_top = dunce::canonicalize(project_top.trim())?;
    let project = dunce::canonicalize(project)?;
    ensure!(
        top != project_top && checkout.strip_prefix(&top)? == project.strip_prefix(&project_top)?,
        "QA requires the corresponding project path in an isolated checkout"
    );
    let common = |dir: &Path| -> anyhow::Result<PathBuf> {
        let path = git_stdout(
            dir,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?;
        Ok(dunce::canonicalize(path.trim())?)
    };
    ensure!(
        common(&project)? == common(checkout)?,
        "QA checkout belongs to another repository"
    );
    ensure!(
        git_optional_stdout(checkout, &["symbolic-ref", "--quiet", "HEAD"])?.is_none()
            && git_stdout(checkout, &["rev-parse", "HEAD"])?.trim() == sha,
        "QA checkout is on the wrong revision or attached to a branch"
    );
    ensure!(
        git_stdout(
            checkout,
            &[
                "status",
                "--porcelain",
                "--untracked-files=all",
                "--ignore-submodules=none"
            ]
        )?
        .is_empty(),
        "QA checkout has local changes; review them before reuse"
    );
    Ok(())
}

pub(super) fn same_batch(old: &Revision, new: &Revision) -> bool {
    old.ready_base == new.ready_base
        && old.pending_branch == new.pending_branch
        && old.ready_branch == new.ready_branch
        && old.destination == new.destination
}

fn changed_paths(project: &Path, from: &str, to: &str) -> anyhow::Result<ChangedPaths> {
    ensure!(
        is_oid(from) && is_oid(to),
        "Invalid revisions for scope proof"
    );
    git_success(project, &["merge-base", "--is-ancestor", from, to])?;
    let range = format!("{from}..{to}");
    let commits = git_stdout(project, &["rev-list", "--parents", &range])?;
    let mut paths = HashSet::new();
    for line in commits.lines() {
        let parents: Vec<_> = line.split_ascii_whitespace().collect();
        ensure!(parents.len() == 2, "Nonlinear refresh requires retesting");
        // Per-commit diffs catch a path changed and then reverted before the
        // tip. With rename detection off, both source and destination count.
        let mut command = waku_exec::command_env::search_path_command("git");
        command.current_dir(project).args([
            "diff-tree",
            "-r",
            "--no-renames",
            "--no-ext-diff",
            "--ignore-submodules=none",
            "--no-commit-id",
            "--name-only",
            "-z",
            parents[1],
            parents[0],
        ]);
        use waku_git::process::{MAX_METADATA_BYTES, OutputLimit, READ_TIMEOUT, output};
        let output = output(
            &mut command,
            std::time::Instant::now() + READ_TIMEOUT,
            OutputLimit::Exact(MAX_METADATA_BYTES),
            None,
        )?;
        ensure!(
            output.status.success(),
            "Git could not verify QA refresh paths"
        );
        ensure!(
            output.stdout.is_ascii(),
            "Non-ASCII paths require retesting"
        );
        for path in std::str::from_utf8(&output.stdout)?.split_terminator('\0') {
            paths.insert(PathBuf::from(path.to_ascii_lowercase()));
        }
    }
    Ok(ChangedPaths {
        from: from.to_owned(),
        paths,
    })
}

fn validate_checks(checks: &[CheckDefinition]) -> anyhow::Result<()> {
    let mut by_id = HashMap::new();
    for check in checks {
        ensure!(
            !check.key.id.trim().is_empty()
                && check.key.version > 0
                && !check.expected_outcome.trim().is_empty(),
            "Invalid Guided QA check identity or outcome"
        );
        ensure!(
            by_id.insert(check.key.id.as_str(), check).is_none(),
            "Duplicate QA check {}",
            check.key.id
        );
        if let Some(paths) = &check.verification_paths {
            ensure!(
                !paths.is_empty()
                    && paths.iter().all(|path| {
                        !path.is_empty()
                            && Path::new(path)
                                .components()
                                .all(|part| matches!(part, Component::Normal(_)))
                    }),
                "Invalid QA verification path for {}",
                check.key.id
            );
        }
    }
    // Kahn's algorithm also rejects unreachable cycles without recursion.
    let mut remaining = HashMap::new();
    let mut dependents = HashMap::<&str, Vec<&str>>::new();
    let mut ready = Vec::new();
    for (id, check) in &by_id {
        let mut seen = HashSet::new();
        for prerequisite in &check.prerequisites {
            ensure!(
                by_id.contains_key(prerequisite.as_str()) && seen.insert(prerequisite),
                "Unknown or repeated prerequisite {prerequisite} for {id}"
            );
            dependents
                .entry(prerequisite.as_str())
                .or_default()
                .push(id);
        }
        remaining.insert(*id, seen.len());
        if seen.is_empty() {
            ready.push(*id);
        }
    }
    let mut visited = 0;
    while let Some(id) = ready.pop() {
        visited += 1;
        for dependent in dependents.get(id).into_iter().flatten() {
            if let Some(count) = remaining.get_mut(dependent) {
                *count -= 1;
                if *count == 0 {
                    ready.push(dependent);
                }
            }
        }
    }
    ensure!(
        visited == checks.len(),
        "QA checklist contains a prerequisite cycle"
    );
    Ok(())
}
