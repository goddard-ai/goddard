//! Pending QA requirements travel with their submission in a separate notes ref.
use crate::git_commit::{git_optional_stdout as optional, git_stdout as git, git_success};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;
use waku_protocol::qa_reports::QaReportRepair;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub id: String,
    pub group: String,
    pub text: String,
    pub scenario: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prerequisites: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_paths: Option<Vec<String>>,
    pub version: u64,
    #[serde(skip)]
    pub commits: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Change {
    id: String,
    previous: u64,
    value: Option<Check>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    report_id: Option<Uuid>,
}
#[derive(Default, Serialize, Deserialize)]
struct Note {
    version: u8,
    changes: Vec<Change>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Branches {
    pub pending: String,
    pub ready: String,
    pub sync: bool,
}

pub(crate) fn notes(branch: &str) -> String {
    format!("refs/notes/goddard/checks/{branch}")
}
pub(crate) fn head(branch: &str) -> String {
    format!("refs/heads/{branch}")
}
pub fn configured(cwd: &Path) -> Result<Option<Branches>> {
    optional(cwd, &["config", "--local", "--get", "goddard.qaBranches"])?
        .map(|s| {
            let b: Branches = serde_json::from_str(&s)?;
            b.validate(cwd)?;
            Ok(b)
        })
        .transpose()
}
impl Branches {
    fn validate(&self, cwd: &Path) -> Result<()> {
        ensure!(
            self.pending != self.ready,
            "Choose different pending and ready branches"
        );
        for b in [&self.ready, &self.pending] {
            ensure!(
                !b.trim().is_empty() && !b.starts_with('-'),
                "Invalid branch name"
            );
            git_success(cwd, &["check-ref-format", &head(b)])?;
        }
        Ok(())
    }
    pub fn configure(&self, cwd: &Path) -> Result<()> {
        let _lock = super::qa_promotion::lock_repository(cwd)?;
        self.validate(cwd)?;
        let default = super::qa::remote_default(cwd)?;
        ensure!(
            self.ready != default && self.pending != default,
            "QA branches must differ from the default branch"
        );
        git_success(
            cwd,
            &[
                "fetch",
                "origin",
                &format!("refs/heads/{default}:refs/remotes/origin/{default}"),
            ],
        )?;
        let mut base = format!("refs/remotes/origin/{default}");
        for b in [&self.ready, &self.pending] {
            let local = head(b);
            if optional(cwd, &["show-ref", "--verify", "--hash", &local])?.is_none() {
                if self.sync
                    && !git(cwd, &["ls-remote", "origin", &local])?
                        .trim()
                        .is_empty()
                {
                    git_success(cwd, &["fetch", "origin", &format!("{local}:{local}")])?;
                } else {
                    git_success(cwd, &["branch", b, &base])?;
                }
            }
            base = local;
        }
        self.sync_heads(cwd)?;
        git_success(
            cwd,
            &[
                "merge-base",
                "--is-ancestor",
                &head(&self.ready),
                &head(&self.pending),
            ],
        )
        .context("Pending must build on ready")?;
        replay(cwd,&self.pending,&head(&self.ready),&head(&self.pending)).context("This pending branch contains commits without valid QA notes. Choose a fresh pending branch or restore its notes.")?;
        // Local-only delivery can enforce the configured default guard offline.
        git_success(
            cwd,
            &["config", "--local", "goddard.qaDefaultBranch", &default],
        )?;
        git_success(
            cwd,
            &[
                "config",
                "--local",
                "goddard.qaBranches",
                &serde_json::to_string(self)?,
            ],
        )?;
        Ok(())
    }
    /// Use the configured origin even if an existing local branch tracks
    /// a different remote. Never merge a competing publisher's queue implicitly.
    pub fn submission_base(&self, cwd: &Path, local: &str) -> Result<String> {
        if !self.sync {
            return Ok(local.into());
        }
        let r = head(&self.pending);
        if git(cwd, &["ls-remote", "origin", &r])?.trim().is_empty() {
            return Ok(local.into());
        }
        let tracking = format!("refs/remotes/origin/{}", self.pending);
        git_success(cwd, &["fetch", "origin", &format!("{r}:{tracking}")])?;
        let remote = git(cwd, &["rev-parse", &tracking])?;
        if git_success(cwd, &["merge-base", "--is-ancestor", &remote, local]).is_ok() {
            return Ok(local.into());
        }
        git_success(cwd, &["merge-base", "--is-ancestor", local, &remote])
            .context("Pending history diverged. Reconcile before submitting")?;
        self.fetch_notes(cwd)?;
        replay(cwd, &self.pending, local, &remote)?;
        Ok(remote)
    }

    pub fn fetch_notes(&self, cwd: &Path) -> Result<()> {
        if !self.sync {
            return Ok(());
        }
        let r = notes(&self.pending);
        if !git(cwd, &["ls-remote", "origin", &r])?.trim().is_empty() {
            let remote = format!("refs/goddard/remote-notes/{}", self.pending);
            git_success(cwd, &["fetch", "origin", &format!("+{r}:{remote}")])?;
            let sha = git(cwd, &["rev-parse", &remote])?;
            let local = optional(cwd, &["show-ref", "--verify", "--hash", &r])?;
            if let Some(old) = &local {
                if git_success(cwd, &["merge-base", "--is-ancestor", sha.trim(), old]).is_ok() {
                    return Ok(());
                }
                git_success(cwd, &["merge-base", "--is-ancestor", old, sha.trim()])
                    .context("QA notes diverged; reconcile before submitting")?;
            }
            git_success(
                cwd,
                &["update-ref", &r, sha.trim(), local.as_deref().unwrap_or("")],
            )?;
        }
        Ok(())
    }
    pub fn publish(&self, cwd: &Path) -> Result<()> {
        if self.sync {
            let r = notes(&self.pending);
            let pending = head(&self.pending);
            git_success(
                cwd,
                &[
                    "push",
                    "--atomic",
                    "origin",
                    &format!("{pending}:{pending}"),
                    &format!("{r}:{r}"),
                ],
            )
            .context(
                "QA landed locally but branch and notes are unsynchronized. Retry merge submit",
            )?;
        }
        Ok(())
    }
}

fn staged(cwd: &Path) -> Result<PathBuf> {
    Ok(
        Path::new(git(cwd, &["rev-parse", "--absolute-git-dir"])?.trim())
            .join("goddard-qa-changes.json"),
    )
}
fn load(cwd: &Path) -> Result<Vec<Change>> {
    match fs::read(staged(cwd)?) {
        Ok(data) => Ok(serde_json::from_slice(&data)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.into()),
    }
}
fn apply(checks: &mut Vec<Check>, changes: Vec<Change>, sha: &str, strict: bool) -> Result<()> {
    for change in changes {
        let index = checks.iter().position(|c| c.id == change.id);
        let old = index.map(|i| &checks[i]);
        ensure!(
            !strict || old.map_or(0, |c| c.version) == change.previous,
            "Check {} changed. Discard stale edits and review qa list",
            change.id
        );
        if let Some(mut value) = change.value {
            ensure!(
                value.id == change.id
                    && !value.text.trim().is_empty()
                    && value.version > change.previous,
                "Invalid QA check"
            );
            value.commits = old.map(|c| c.commits.clone()).unwrap_or_default();
            if !sha.is_empty() {
                value.commits.push(sha.to_owned());
            }
            if let Some(i) = index {
                checks[i] = value;
            } else {
                checks.push(value);
            }
        } else if let Some(i) = index {
            checks.remove(i);
        }
    }
    Ok(())
}
pub fn replay(cwd: &Path, branch: &str, base: &str, snapshot: &str) -> Result<Vec<Check>> {
    replay_with_repairs(cwd, branch, base, snapshot).map(|(checks, _)| checks)
}

/// Replay report links from the same validated notes as the checklist.
pub fn replay_with_repairs(
    cwd: &Path,
    branch: &str,
    base: &str,
    snapshot: &str,
) -> Result<(Vec<Check>, Vec<(Uuid, QaReportRepair)>)> {
    let mut checks = vec![];
    let mut repairs = vec![];
    let r = notes(branch);
    let history = git(
        cwd,
        &[
            "rev-list",
            "--reverse",
            "--first-parent",
            &format!("{base}..{snapshot}"),
        ],
    )?;
    for sha in history.lines() {
        let note = read_note(cwd, &r, sha)?;
        repairs.extend(repair_links(&note, sha)?);
        apply(&mut checks, note.changes, sha, false)?;
    }
    Ok((checks, repairs))
}

fn read_note(cwd: &Path, notes_ref: &str, sha: &str) -> Result<Note> {
    let data = git(cwd, &["notes", &format!("--ref={notes_ref}"), "show", sha])
        .with_context(|| format!("Missing QA note for {sha}. Sync the notes before review"))?;
    parse_note(sha, &data)
}

fn parse_note(sha: &str, data: &str) -> Result<Note> {
    let note: Note = serde_json::from_str(data)?;
    ensure!(note.version == 1, "Unsupported QA note on {sha}");
    Ok(note)
}

fn repair_links(note: &Note, sha: &str) -> Result<Vec<(Uuid, QaReportRepair)>> {
    let mut links = Vec::new();
    for change in &note.changes {
        let Some(report) = change.report_id else {
            continue;
        };
        let check = change
            .value
            .as_ref()
            .context("A repair note must request a retest")?;
        ensure!(
            !report.is_nil()
                && change.previous > 0
                && check.id == change.id
                && check.version.checked_sub(1) == Some(change.previous),
            "Invalid QA report link in note on {sha}"
        );
        links.push((
            report,
            QaReportRepair {
                check_id: check.id.clone(),
                landed_sha: sha.to_string(),
                retest_check_version: check.version,
            },
        ));
    }
    Ok(links)
}

/// Verify that a repair link is recorded on the configured pending history.
pub fn verify_report_repair(cwd: &Path, report: Uuid, repair: &QaReportRepair) -> Result<()> {
    ensure!(
        matches!(repair.landed_sha.len(), 40 | 64)
            && repair
                .landed_sha
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit()),
        "The repair needs a full landed commit ID"
    );
    let branches = configured(cwd)?.context("Configure QA in Goddard first")?;
    git_success(
        cwd,
        &[
            "merge-base",
            "--is-ancestor",
            &repair.landed_sha,
            &head(&branches.pending),
        ],
    )
    .context("The repair is unavailable on the pending branch")?;
    let note = read_note(cwd, &notes(&branches.pending), &repair.landed_sha)?;
    ensure!(
        repair_links(&note, &repair.landed_sha)?
            .iter()
            .any(|(id, link)| *id == report && link == repair),
        "The landed QA note does not link this report to that retest"
    );
    Ok(())
}

pub(crate) fn apply_note(checks: &mut Vec<Check>, sha: &str, data: &str) -> Result<()> {
    let note = parse_note(sha, data)?;
    repair_links(&note, sha)?;
    apply(checks, note.changes, sha, false)
}
pub fn attach(cwd: &Path, b: &Branches, parent: &str, sha: &str) -> Result<()> {
    let changes = load(cwd)?;
    let mut checks = replay(cwd, &b.pending, &head(&b.ready), parent)?;
    apply(&mut checks, changes.clone(), sha, true)?;
    let data = serde_json::to_string(&Note {
        version: 1,
        changes,
    })?;
    let arg = format!("--ref={}", notes(&b.pending));
    if let Some(existing) = optional(cwd, &["notes", &arg, "show", sha])? {
        ensure!(existing == data, "Conflicting QA note for {sha}");
    } else {
        git_success(cwd, &["notes", &arg, "add", "-m", &data, sha])?;
    }
    Ok(())
}
pub fn clear(cwd: &Path) -> Result<()> {
    let file = staged(cwd)?;
    if file.try_exists()? {
        fs::remove_file(file)?;
    }
    Ok(())
}
pub fn cli(cwd: &Path, args: &[String]) -> Result<String> {
    const HELP: &str = "qa list | add --text TEXT [--group NAME] [--scenario NAME] | update ID [--text TEXT] [--group NAME] [--scenario NAME] | remove ID | retest ID [--report REPORT_ID] | discard. Add/update also accept --title TEXT, --requires ID[,ID...] and --scope PATH[,PATH...]. Edits are staged in this worktree for merge submit.";
    let op = args.first().map(String::as_str).unwrap_or("help");
    if matches!(op, "help" | "--help") {
        return Ok(HELP.into());
    }
    if matches!(op, "list" | "discard") {
        ensure!(args.len() == 1, HELP);
    }
    if op == "discard" {
        clear(cwd)?;
        return Ok("Discarded staged QA edits".into());
    }
    let b = configured(cwd)?.context("Configure QA in Goddard first")?;
    let mut checks = replay(cwd, &b.pending, &head(&b.ready), &head(&b.pending))?;
    let mut changes = load(cwd)?;
    apply(&mut checks, changes.clone(), "", true)?;
    if op == "list" {
        return Ok(serde_json::to_string_pretty(&checks)?);
    }
    ensure!(matches!(op, "add" | "update" | "remove" | "retest"), HELP);
    let mut args = args[1..].iter();
    let mut check = if op == "add" {
        Check {
            id: Uuid::new_v4().to_string(),
            group: "General".into(),
            text: String::new(),
            scenario: None,
            title: None,
            prerequisites: Vec::new(),
            verification_paths: None,
            version: 0,
            commits: vec![],
        }
    } else {
        let id = args.next().context(HELP)?;
        checks
            .into_iter()
            .find(|c| &c.id == id)
            .context("Unknown check ID")?
    };
    let report_id = if op == "retest" {
        args.next()
            .map(|flag| {
                ensure!(flag == "--report", HELP);
                let report =
                    Uuid::parse_str(args.next().context(HELP)?).context("Invalid QA report ID")?;
                ensure!(!report.is_nil(), "Invalid QA report ID");
                Ok::<_, anyhow::Error>(report)
            })
            .transpose()?
    } else {
        None
    };
    while let Some(key) = args.next() {
        ensure!(matches!(op, "add" | "update"), HELP);
        let val = args.next().context(HELP)?.trim().to_owned();
        match key.as_str() {
            "--text" => check.text = val,
            "--group" => check.group = val,
            "--scenario" => check.scenario = (!val.is_empty()).then_some(val),
            "--title" => check.title = (!val.is_empty()).then_some(val),
            "--requires" => check.prerequisites = comma_values(&val),
            "--scope" => check.verification_paths = (!val.is_empty()).then(|| comma_values(&val)),
            _ => anyhow::bail!(HELP),
        }
    }
    ensure!(!check.text.is_empty(), HELP);
    let id = check.id.clone();
    let previous = check.version;
    check.version += 1;
    changes.push(Change {
        id: id.clone(),
        previous,
        value: (op != "remove").then_some(check),
        report_id,
    });
    let path = staged(cwd)?;
    let tmp = path.with_extension(Uuid::new_v4().to_string());
    fs::write(&tmp, serde_json::to_vec(&changes)?)?;
    fs::rename(tmp, path)?;
    Ok(format!("Staged {op} {id}"))
}

fn comma_values(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect()
}

impl Branches {
    pub fn sync_heads(&self, cwd: &Path) -> Result<()> {
        if !self.sync {
            return Ok(());
        }
        self.fetch_notes(cwd)?;
        for branch in [&self.ready, &self.pending] {
            let r = head(branch);
            if git(cwd, &["ls-remote", "origin", &r])?.trim().is_empty() {
                continue;
            }
            let remote = format!("refs/remotes/origin/{branch}");
            git_success(cwd, &["fetch", "origin", &format!("{r}:{remote}")])?;
            let local = git(cwd, &["rev-parse", &r])?;
            let upstream = git(cwd, &["rev-parse", &remote])?;
            if local.trim() != upstream.trim() {
                git_success(
                    cwd,
                    &["merge-base", "--is-ancestor", local.trim(), upstream.trim()],
                )
                .context("Local QA history differs from origin. Reconcile it before review")?;
                git_success(cwd, &["fetch", "origin", &format!("{r}:{r}")])
                    .context("Cannot advance a checked-out or divergent branch")?;
            }
        }
        Ok(())
    }
}

/// A cheap cache key for the desktop's project-wide QA badge.
pub fn tips(cwd: &Path, ready: &str, pending: &str) -> Result<String> {
    Ok(git(
        cwd,
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            &head(ready),
            &head(pending),
            &notes(pending),
        ],
    )?)
}
pub fn count(cwd: &Path, ready: &str, pending: &str) -> Result<Option<usize>> {
    let base = git(cwd, &["rev-parse", &head(ready)])?;
    let sha = git(cwd, &["rev-parse", &head(pending)])?;
    if base == sha {
        return Ok(None);
    }
    git_success(cwd, &["merge-base", "--is-ancestor", &base, &sha])?;
    Ok(Some(replay(cwd, pending, &base, &sha)?.len()))
}

#[cfg(test)]
mod host_tests {
    use super::*;

    #[test]
    fn guided_qa_report_link_replays_from_the_landed_retest_note() -> Result<()> {
        let report = Uuid::new_v4();
        let root = std::env::temp_dir().join(format!("goddard-qa-retest-{report}"));
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        fs::create_dir(&root)?;
        let fixture = Fixture(root);
        let repo = &fixture.0;
        git_success(repo, &["init", "-b", "dev"])?;
        git_success(repo, &["config", "user.name", "QA Fixture"])?;
        git_success(repo, &["config", "user.email", "qa@example.test"])?;
        git_success(repo, &["commit", "--allow-empty", "-m", "Initial state"])?;
        git_success(repo, &["branch", "next"])?;
        let base = git(repo, &["rev-parse", "HEAD"])?;
        let branches = Branches {
            pending: "dev".into(),
            ready: "next".into(),
            sync: false,
        };
        git_success(
            repo,
            &[
                "config",
                "goddard.qaBranches",
                &serde_json::to_string(&branches)?,
            ],
        )?;

        cli(repo, &["add".into(), "--text".into(), "Pin Atlas".into()])?;
        git_success(repo, &["commit", "--allow-empty", "-m", "Feature"])?;
        let first = git(repo, &["rev-parse", "HEAD"])?;
        attach(repo, &branches, &base, &first)?;
        clear(repo)?;
        let check = replay(repo, "dev", &base, &first)?.remove(0);
        cli(
            repo,
            &[
                "retest".into(),
                check.id.clone(),
                "--report".into(),
                report.to_string(),
            ],
        )?;
        git_success(repo, &["commit", "--allow-empty", "-m", "Repair"])?;
        let repaired = git(repo, &["rev-parse", "HEAD"])?;
        attach(repo, &branches, &first, &repaired)?;

        let (checks, links) = replay_with_repairs(repo, "dev", &base, &repaired)?;
        assert_eq!(checks[0].version, check.version + 1);
        assert_eq!(checks[0].text, check.text);
        let repair = QaReportRepair {
            check_id: check.id,
            landed_sha: repaired,
            retest_check_version: checks[0].version,
        };
        assert_eq!(links, [(report, repair.clone())]);
        verify_report_repair(repo, report, &repair)?;
        assert!(verify_report_repair(repo, Uuid::nil(), &repair).is_err());
        Ok(())
    }
}
