//! Boss memory access, process-local proposals, and project memory.

use super::*;
use anyhow::{Context as _, anyhow, bail};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;
use waku_protocol::boss::{BossResult, MemoryMigrationCandidate, MemoryMigrationReport};

pub fn project_bucket_id(path: &Path) -> String {
    // Git's common directory is stable across linked worktrees. Fall back to
    // the canonical project path for non-Git projects.
    let common_dir = std::process::Command::new("git")
        .args(["rev-parse", "--git-common-dir"])
        .current_dir(path)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|value| path.join(value.trim()))
        .and_then(|value| fs::canonicalize(value).ok());
    let stable_path = common_dir
        .or_else(|| fs::canonicalize(path).ok())
        .unwrap_or_else(|| path.to_path_buf());
    let digest = Sha256::digest(stable_path.to_string_lossy().as_bytes());
    let key: String = digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("project-{key}")
}

/// Resolve a `--project` reference — a registered project's name or id, or
/// an absolute project root — to a canonical directory path.
fn resolve_project_reference(
    projects: &[waku_protocol::model::Project],
    reference: &str,
) -> anyhow::Result<PathBuf> {
    if let Some(id) = waku_protocol::persistence::resolve_named_search_project(projects, reference)
        && let Some(project) = projects.iter().find(|project| project.id == id)
    {
        return Ok(project.path.clone());
    }
    let path = PathBuf::from(reference);
    anyhow::ensure!(
        path.is_absolute(),
        "project `{reference}` is unknown to the daemon"
    );
    fs::canonicalize(&path).with_context(|| format!("project `{reference}` does not exist"))
}

/// Pick the concrete bucket a memory operation targets. `project` resolves
/// through the registered-project catalog or an absolute path; an absent
/// pair falls back to the caller's assigned project. The returned path is
/// the project root when the target is project-derived so the caller can
/// lazily materialize the bucket.
fn resolve_memory_bucket(
    bucket: &Option<String>,
    project: &Option<String>,
    own_project: Option<&Path>,
    projects: &[waku_protocol::model::Project],
) -> anyhow::Result<(String, Option<PathBuf>)> {
    match (bucket, project) {
        (Some(_), Some(_)) => bail!("pass a bucket or a project, not both"),
        (_, Some(reference)) => {
            let path = resolve_project_reference(projects, reference)?;
            Ok((project_bucket_id(&path), Some(path)))
        }
        (Some(bucket), None) => Ok((bucket.clone(), None)),
        (None, None) => own_project
            .map(|path| (project_bucket_id(path), Some(path.to_path_buf())))
            .ok_or_else(|| anyhow!("memory operation needs a bucket or a project")),
    }
}

/// One decorated note in the `Feed` result — the original record plus the
/// provenance a unified feed needs: bucket label and project association.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct MemoryFeedRecord<'a> {
    id: &'a str,
    bucket_id: &'a str,
    bucket: &'a str,
    sequence: u64,
    kind: waku_protocol::boss::MemoryNoteKind,
    text: &'a str,
    created_at: u64,
    /// `None` when the bucket is confirmed to have no project association —
    /// the feed's "No project" grouping, distinct from an unresolved one.
    #[serde(skip_serializing_if = "Option::is_none")]
    project: Option<MemoryFeedProject<'a>>,
}

/// A record's repository association, keyed by the project bucket id so
/// worktrees of one repository collapse to a single feed filter entry.
/// `id`/`name` stay `None` when no catalog project resolves — the feed's
/// "Unknown project" grouping.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct MemoryFeedProject<'a> {
    key: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

/// A note kind as the protocol labels it.
fn memory_feed_note_kind(
    kind: waku_memory_engine::buckets::NoteKind,
) -> waku_protocol::boss::MemoryNoteKind {
    match kind {
        waku_memory_engine::buckets::NoteKind::Fact => waku_protocol::boss::MemoryNoteKind::Fact,
        waku_memory_engine::buckets::NoteKind::Observation => {
            waku_protocol::boss::MemoryNoteKind::Observation
        }
        waku_memory_engine::buckets::NoteKind::Question => {
            waku_protocol::boss::MemoryNoteKind::Question
        }
    }
}

/// The `(bucket, project)` selectors of the bucket-addressed memory ops.
fn memory_bucket_ref(
    operation: &waku_protocol::boss::MemoryOperation,
) -> Option<(&Option<String>, &Option<String>)> {
    use waku_protocol::boss::MemoryOperation;
    match operation {
        MemoryOperation::Overview {
            bucket, project, ..
        }
        | MemoryOperation::Record {
            bucket, project, ..
        }
        | MemoryOperation::SubmitSummary {
            bucket, project, ..
        }
        | MemoryOperation::Scan {
            bucket, project, ..
        }
        | MemoryOperation::ZoomBucket {
            bucket, project, ..
        }
        | MemoryOperation::Retract {
            bucket, project, ..
        } => Some((bucket, project)),
        MemoryOperation::Confirm { .. }
        | MemoryOperation::ListBuckets
        | MemoryOperation::CreateBucket { .. }
        | MemoryOperation::Feed
        | MemoryOperation::MigrateLegacy { .. } => None,
    }
}

const LEGACY_MEMORY_FILE_BYTES: u64 = 256 * 1024;
const LEGACY_MEMORY_NOTE_LIMIT: usize = 256;
const LEGACY_MEMORY_TOTAL_BYTES: usize = 2 * 1024 * 1024;
const LEGACY_MEMORY_PART_BYTES: usize = 56 * 1024;

fn legacy_memory_candidates(
    boss_root: &Path,
    source: &str,
) -> anyhow::Result<Vec<MemoryMigrationCandidate>> {
    let roots = if source == "boss" {
        vec![
            (boss_root.join("files/memory"), "boss/memory".to_owned()),
            (
                boss_root.join("files/memory-engine"),
                "boss/memory-engine".to_owned(),
            ),
        ]
    } else {
        let project = PathBuf::from(source);
        anyhow::ensure!(
            project.is_absolute(),
            "project memory source must be an absolute project root or 'boss'"
        );
        let project = fs::canonicalize(&project).context("project memory source does not exist")?;
        anyhow::ensure!(
            project.is_dir(),
            "project memory source must be a directory"
        );
        vec![
            (
                project.join(".goddard/memory"),
                format!("project/{}/.goddard/memory", project_bucket_id(&project)),
            ),
            (
                project.join(".goddard/memory-engine"),
                format!(
                    "project/{}/.goddard/memory-engine",
                    project_bucket_id(&project)
                ),
            ),
        ]
    };

    fn visit(
        path: &Path,
        relative: &Path,
        source_prefix: &str,
        out: &mut Vec<MemoryMigrationCandidate>,
    ) -> anyhow::Result<()> {
        if !path.exists() {
            return Ok(());
        }
        let mut entries = fs::read_dir(path)
            .with_context(|| format!("could not list {}", path.display()))?
            .collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let file_type = entry.file_type()?;
            if file_type.is_symlink() {
                continue;
            }
            let child = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let child_relative = relative.join(name.as_ref());
            if file_type.is_dir() {
                // Plan documents remain documents and are excluded even if
                // an old installation still has the former memory/plans path.
                if child_relative
                    .components()
                    .any(|part| part.as_os_str() == "plans")
                {
                    continue;
                }
                visit(&child, &child_relative, source_prefix, out)?;
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            let is_log = child.file_name().is_some_and(|name| name == "LOG.txt");
            let is_markdown = child.extension().is_some_and(|ext| ext == "md");
            if !is_log && !is_markdown {
                continue;
            }
            let metadata = entry.metadata()?;
            anyhow::ensure!(
                metadata.len() <= LEGACY_MEMORY_FILE_BYTES,
                "legacy memory file exceeds 256 KiB: {}",
                child.display()
            );
            let content = fs::read_to_string(&child)
                .with_context(|| format!("legacy memory file is not UTF-8: {}", child.display()))?;
            let source = format!("{source_prefix}/{}", child_relative.to_string_lossy());
            if is_log {
                for (index, line) in content.lines().enumerate() {
                    let text =
                        serde_json::from_str::<String>(line).unwrap_or_else(|_| line.to_owned());
                    if !text.trim().is_empty() {
                        push_legacy_candidate(out, format!("{source}#{}", index + 1), &text)?;
                    }
                }
            } else {
                let text = markdown_body(&content).trim().to_owned();
                if !text.is_empty() {
                    push_legacy_candidate(out, source, &text)?;
                }
            }
        }
        Ok(())
    }

    fn markdown_body(content: &str) -> &str {
        if let Some(rest) = content.strip_prefix("---\n")
            && let Some(end) = rest.find("\n---\n")
        {
            return &rest[end + 5..];
        }
        content
    }

    let mut candidates = Vec::new();
    for (path, prefix) in roots {
        visit(&path, Path::new(""), &prefix, &mut candidates)?;
    }
    Ok(candidates)
}

fn push_legacy_candidate(
    out: &mut Vec<MemoryMigrationCandidate>,
    source: String,
    text: &str,
) -> anyhow::Result<()> {
    let mut start = 0;
    let mut part = 1;
    while start < text.len() {
        let mut end = (start + LEGACY_MEMORY_PART_BYTES).min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let source = if text.len() > LEGACY_MEMORY_PART_BYTES {
            format!("{source}#part-{part}")
        } else {
            source.clone()
        };
        out.push(MemoryMigrationCandidate {
            source,
            text: text[start..end].to_owned(),
        });
        start = end;
        part += 1;
        let total_bytes = out
            .iter()
            .map(|candidate| candidate.text.len())
            .sum::<usize>();
        anyhow::ensure!(
            out.len() <= LEGACY_MEMORY_NOTE_LIMIT,
            "legacy memory source exceeds {LEGACY_MEMORY_NOTE_LIMIT} notes"
        );
        anyhow::ensure!(
            total_bytes <= LEGACY_MEMORY_TOTAL_BYTES,
            "legacy memory source exceeds 2 MiB; import a narrower source"
        );
    }
    Ok(())
}

/// Session-start project-memory injection budget: one rendered line per
/// overview item, bounded overall like the boss work digest.
const MEMORY_DIGEST_ITEM_CAP: usize = 480;
const MEMORY_DIGEST_CAP: usize = 6_000;

// Proposals are deliberately process-local: restarting the daemon abandons
// them. One per caller and a global bound keep abandoned drafts inexpensive.
const MEMORY_PROPOSAL_TTL: std::time::Duration = std::time::Duration::from_secs(600);
const MAX_MEMORY_PROPOSALS: usize = 128;

pub(super) struct PendingMemory {
    id: Uuid,
    bucket: String,
    kind: waku_protocol::boss::MemoryNoteKind,
    text: String,
    retry_key: String,
    created: std::time::Instant,
    recorded: Option<serde_json::Value>,
}

impl BossService {
    /// The bucket-memory surface behind `BossOperation::Memory`. The boss
    /// sees and mints every bucket; an employee reaches its granted buckets
    /// plus its assigned project's shared one. Any other session — an
    /// ordinary task agent — reaches only `caller_project`'s bucket,
    /// resolved by the daemon from the task's registered project, with
    /// the same read+insert grant an employee's own project gets.
    /// Named-personal buckets stay boss-owned: nothing grants them to a
    /// non-employee caller.
    pub fn memory(
        &self,
        caller: Option<Uuid>,
        caller_project: Option<PathBuf>,
        operation: waku_protocol::boss::MemoryOperation,
    ) -> anyhow::Result<BossResult> {
        use waku_protocol::boss::MemoryOperation;

        let mut proposals = self.memory_proposals.lock();
        let state = self.document();
        proposals.retain(|_, proposal| proposal.created.elapsed() < MEMORY_PROPOSAL_TTL);
        let confirmation_bucket = match &operation {
            MemoryOperation::Confirm { proposal_id } => Some(
                proposals.get(&caller)
                    .filter(|proposal| proposal.id == *proposal_id)
                    .context("unknown or expired memory proposal; propose the note again and reconsider it")?
                    .bucket.clone(),
            ),
            _ => None,
        };
        let boss_principal = caller.is_none_or(|id| self.has_boss_authority(id));
        let principal = if boss_principal {
            "boss".to_owned()
        } else {
            caller.context("missing Boss caller")?.to_string()
        };
        let buckets =
            waku_memory_engine::buckets::BucketStore::open(self.root.join("files/memory-engine"))?;
        let mut known_buckets = buckets.list_buckets()?;
        let active_employee = caller.filter(|caller| {
            state
                .employees
                .iter()
                .any(|employee| employee.session_id == *caller && !employee.expired())
        });
        let own_project_path = active_employee
            .and_then(|session| self.projects.lock().get(&session).cloned())
            .or_else(|| {
                // A caller outside the roster — an ordinary task agent —
                // falls back to the project the daemon resolved for its
                // session. Boss principals never need the fallback (they
                // see every bucket) and roster members keep their recorded
                // run directory.
                caller
                    .filter(|id| !boss_principal && !self.is_employee(*id))
                    .and(caller_project.clone())
            });
        let own_bucket_id = own_project_path.as_deref().map(project_bucket_id);
        // `project` references resolve through the registered-project
        // catalog; an absent target defaults to the caller's project.
        let (resolved_bucket, resolved_project) = match memory_bucket_ref(&operation) {
            Some((bucket, project)) => {
                let catalog = self
                    .project_catalog
                    .lock()
                    .as_ref()
                    .map(|get| get())
                    .unwrap_or_default();
                let (id, path) =
                    resolve_memory_bucket(bucket, project, own_project_path.as_deref(), &catalog)?;
                (Some(id), path)
            }
            None => (confirmation_bucket, None),
        };
        // Project buckets materialize on first touch: the caller's own
        // always, an explicitly named one only for the boss — an
        // employee naming a foreign project must not mint it.
        for path in [
            own_project_path,
            resolved_project.filter(|_| boss_principal),
        ]
        .into_iter()
        .flatten()
        {
            let bucket_id = project_bucket_id(&path);
            if known_buckets.iter().any(|bucket| bucket.id == bucket_id) {
                continue;
            }
            let name = path
                .file_name()
                .and_then(|part| part.to_str())
                .unwrap_or("Project")
                .to_owned();
            let bucket = waku_memory_engine::buckets::Bucket {
                id: bucket_id.clone(),
                name,
                purpose: "Selective project recall: concise, sourced context costly to rediscover; not documentation, work status, or operating rules".into(),
                project_id: Some(bucket_id),
            };
            buckets.create_bucket(&bucket)?;
            known_buckets.push(bucket);
        }
        let granted_bucket_ids = if boss_principal {
            Vec::new()
        } else {
            state
                .employees
                .iter()
                .find(|employee| Some(employee.session_id) == caller && !employee.expired())
                .map(|employee| employee.permissions.bucket_ids.clone())
                .unwrap_or_default()
        };
        let visible_buckets = known_buckets
            .iter()
            .filter(|bucket| {
                boss_principal
                    || Some(bucket.id.as_str()) == own_bucket_id.as_deref()
                    || granted_bucket_ids.contains(&bucket.id)
            })
            .cloned()
            .collect::<Vec<_>>();
        let bucket_access = waku_memory_engine::buckets::BucketAccess {
            buckets: known_buckets.clone(),
            grants: visible_buckets
                .iter()
                .map(|bucket| waku_memory_engine::buckets::BucketGrant {
                    bucket_id: bucket.id.clone(),
                    principal_id: principal.clone(),
                    read: true,
                    insert: true,
                })
                .collect(),
            boss: boss_principal,
        };
        let mut bucket_list = Vec::new();
        let mut overview = None;
        let mut notes = Vec::new();
        let mut compression = None;
        let mut bucket = None;
        let mut recorded = None;
        let mut proposal = None;
        let mut retracted = None;
        let mut migration = None;
        let mut feed = None;
        match operation {
            MemoryOperation::ListBuckets => {
                bucket_list = visible_buckets
                    .iter()
                    .map(serde_json::to_value)
                    .collect::<std::result::Result<Vec<_>, _>>()?;
            }
            MemoryOperation::CreateBucket { name, purpose } => {
                anyhow::ensure!(boss_principal, "only the Boss can create memory buckets");
                let name = name.trim();
                anyhow::ensure!(!name.is_empty(), "bucket name cannot be empty");
                let slug = name
                    .to_ascii_lowercase()
                    .chars()
                    .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
                    .collect::<String>();
                let id = format!("{}-{}", slug.trim_matches('-'), Uuid::new_v4());
                let created = waku_memory_engine::buckets::Bucket {
                    id: id.clone(),
                    name: name.to_owned(),
                    purpose,
                    project_id: None,
                };
                buckets.create_bucket(&created)?;
                bucket_list.push(serde_json::to_value(created)?);
            }
            MemoryOperation::Overview { .. } => {
                let bucket_id = resolved_bucket
                    .clone()
                    .expect("bucket-addressed ops resolve a target");
                bucket = Some(bucket_id.clone());
                let result = buckets.overview(&bucket_access, &principal, &bucket_id)?;
                compression = result
                    .compression
                    .as_ref()
                    .map(serde_json::to_value)
                    .transpose()?;
                overview = Some(serde_json::to_value(result)?);
            }
            MemoryOperation::Record {
                kind,
                text,
                retry_key,
                ..
            } => {
                let bucket_id = resolved_bucket.clone().expect("record resolves a bucket");
                buckets.validate_insert(
                    &bucket_access,
                    &principal,
                    &bucket_id,
                    &text,
                    &retry_key,
                )?;
                anyhow::ensure!(
                    proposals.contains_key(&caller) || proposals.len() < MAX_MEMORY_PROPOSALS,
                    "too many pending memory proposals; try again after they expire"
                );
                let same = proposals.get(&caller).is_some_and(|pending| {
                    pending.recorded.is_none()
                        && pending.bucket == bucket_id
                        && pending.kind == kind
                        && pending.text == text
                        && pending.retry_key == retry_key
                });
                if !same {
                    proposals.insert(
                        caller,
                        PendingMemory {
                            id: Uuid::new_v4(),
                            bucket: bucket_id.clone(),
                            kind,
                            text,
                            retry_key,
                            created: std::time::Instant::now(),
                            recorded: None,
                        },
                    );
                }
                let pending = proposals.get(&caller).expect("proposal was inserted");
                proposal = Some(serde_json::json!({
                    "id": pending.id,
                    "kind": pending.kind,
                    "text": pending.text,
                    "review": format!("Not saved to memory. Reconsider this exact proposed note. {}", waku_protocol::boss::MEMORY_RECORDING_GUIDANCE),
                    "confirmCommand": format!("goddard-agent memory confirm {}", pending.id),
                    "expiresInSeconds": MEMORY_PROPOSAL_TTL.saturating_sub(pending.created.elapsed()).as_secs(),
                }));
                bucket = Some(bucket_id);
            }
            MemoryOperation::Confirm { .. } => {
                let pending = proposals
                    .get_mut(&caller)
                    .expect("confirmation was resolved");
                buckets.validate_insert(
                    &bucket_access,
                    &principal,
                    &pending.bucket,
                    &pending.text,
                    &pending.retry_key,
                )?;
                bucket = Some(pending.bucket.clone());
                if let Some(note) = &pending.recorded {
                    // A lost-response retry returns its receipt without inserting
                    // again, even if the original note was subsequently retracted.
                    recorded = Some(note.clone());
                } else {
                    let kind = match pending.kind {
                        waku_protocol::boss::MemoryNoteKind::Fact => {
                            waku_memory_engine::buckets::NoteKind::Fact
                        }
                        waku_protocol::boss::MemoryNoteKind::Observation => {
                            waku_memory_engine::buckets::NoteKind::Observation
                        }
                        waku_protocol::boss::MemoryNoteKind::Question => {
                            waku_memory_engine::buckets::NoteKind::Question
                        }
                    };
                    let result = buckets.insert(
                        &bucket_access,
                        &principal,
                        &pending.bucket,
                        kind,
                        &pending.text,
                        &pending.retry_key,
                    )?;
                    recorded = Some(serde_json::to_value(result.note)?);
                    pending.recorded = recorded.clone();
                    compression = result.compression.map(serde_json::to_value).transpose()?;
                }
            }
            MemoryOperation::Retract { note_id, .. } => {
                let bucket_id = resolved_bucket
                    .clone()
                    .expect("bucket-addressed ops resolve a target");
                bucket = Some(bucket_id.clone());
                let note = buckets.retract(&bucket_access, &principal, &bucket_id, &note_id)?;
                retracted = Some(serde_json::to_value(note)?);
            }
            MemoryOperation::SubmitSummary {
                start, end, text, ..
            } => {
                let bucket_id = resolved_bucket
                    .clone()
                    .expect("bucket-addressed ops resolve a target");
                bucket = Some(bucket_id.clone());
                compression = buckets
                    .submit_summary(&bucket_access, &principal, &bucket_id, start, end, &text)?
                    .map(serde_json::to_value)
                    .transpose()?;
            }
            MemoryOperation::Scan { query, .. } => {
                let bucket_id = resolved_bucket
                    .clone()
                    .expect("bucket-addressed ops resolve a target");
                bucket = Some(bucket_id.clone());
                notes = buckets
                    .search(&bucket_access, &principal, &bucket_id, &query)?
                    .into_iter()
                    .map(serde_json::to_value)
                    .collect::<std::result::Result<Vec<_>, _>>()?;
            }
            MemoryOperation::ZoomBucket { start, end, .. } => {
                let bucket_id = resolved_bucket
                    .clone()
                    .expect("bucket-addressed ops resolve a target");
                bucket = Some(bucket_id.clone());
                notes = buckets
                    .zoom(&bucket_access, &principal, &bucket_id, start, end)?
                    .into_iter()
                    .map(serde_json::to_value)
                    .collect::<std::result::Result<Vec<_>, _>>()?;
            }
            MemoryOperation::Feed => {
                // Associate each project bucket with the catalog projects
                // whose repository minted it: `project_bucket_id` keys on the
                // repository's git common dir, so worktrees of one checkout
                // land on the same bucket — and the same feed filter entry.
                let mut catalog = self
                    .project_catalog
                    .lock()
                    .as_ref()
                    .map(|get| get())
                    .unwrap_or_default();
                waku_protocol::model::Project::resolve_display_names(&mut catalog);
                let mut catalog_by_bucket: std::collections::HashMap<
                    String,
                    Vec<&waku_protocol::model::Project>,
                > = std::collections::HashMap::new();
                for project in &catalog {
                    catalog_by_bucket
                        .entry(project_bucket_id(&project.path))
                        .or_default()
                        .push(project);
                }
                let mut decorated: Vec<(
                    &waku_memory_engine::buckets::Bucket,
                    waku_memory_engine::buckets::BucketNote,
                )> = Vec::new();
                for bucket in &visible_buckets {
                    for note in buckets.notes(&bucket_access, &principal, &bucket.id)? {
                        decorated.push((bucket, note));
                    }
                }
                // Newest first; equal stamps order deterministically so a
                // resend renders identically and rows never reshuffle.
                decorated.sort_by(|(a_bucket, a), (b_bucket, b)| {
                    b.created_at
                        .cmp(&a.created_at)
                        .then(a_bucket.id.cmp(&b_bucket.id))
                        .then(b.sequence.cmp(&a.sequence))
                });
                let records = decorated
                    .iter()
                    .map(|(bucket, note)| {
                        let project = bucket.project_id.as_deref().map(|key| {
                            catalog_by_bucket
                                .get(key)
                                .and_then(|members| {
                                    // The representative project label — the
                                    // earliest registered member reads as the
                                    // repository's ordinary checkout.
                                    members
                                        .iter()
                                        .min_by(|a, b| {
                                            (a.created_at, &a.name, &a.path).cmp(&(
                                                b.created_at,
                                                &b.name,
                                                &b.path,
                                            ))
                                        })
                                        .map(|rep| MemoryFeedProject {
                                            key,
                                            id: Some(rep.id),
                                            name: Some(rep.display_name()),
                                        })
                                })
                                .unwrap_or(MemoryFeedProject {
                                    key,
                                    id: None,
                                    name: None,
                                })
                        });
                        MemoryFeedRecord {
                            id: &note.id,
                            bucket_id: &bucket.id,
                            bucket: &bucket.name,
                            sequence: note.sequence,
                            kind: memory_feed_note_kind(note.kind),
                            text: &note.text,
                            created_at: note.created_at,
                            project,
                        }
                    })
                    .collect::<Vec<_>>();
                feed = Some(serde_json::json!({ "records": records }));
            }
            MemoryOperation::MigrateLegacy {
                bucket: bucket_id,
                source,
                dry_run,
            } => {
                anyhow::ensure!(boss_principal, "legacy memory migration is Boss-only");
                anyhow::ensure!(
                    known_buckets.iter().any(|known| known.id == bucket_id),
                    "unknown memory bucket {bucket_id}"
                );
                let candidates = legacy_memory_candidates(&self.root, &source)?;
                anyhow::ensure!(
                    dry_run || caller.is_none(),
                    "agents must propose and confirm individual memories; direct legacy import is human-only"
                );
                if !dry_run {
                    for candidate in &candidates {
                        let text =
                            format!("Imported from {}\n\n{}", candidate.source, candidate.text);
                        let retry_key = format!(
                            "legacy-{}",
                            Sha256::digest(
                                format!("{}\0{}", candidate.source, candidate.text).as_bytes()
                            )
                            .iter()
                            .map(|byte| format!("{byte:02x}"))
                            .collect::<String>()
                        );
                        let result = buckets.insert(
                            &bucket_access,
                            &principal,
                            &bucket_id,
                            waku_memory_engine::buckets::NoteKind::Observation,
                            &text,
                            &retry_key,
                        )?;
                        compression = result.compression.map(serde_json::to_value).transpose()?;
                    }
                }
                bucket = Some(bucket_id.clone());
                migration = Some(MemoryMigrationReport {
                    bucket: bucket_id,
                    source,
                    dry_run,
                    imported: if dry_run { 0 } else { candidates.len() },
                    candidates,
                });
            }
        }
        let bucket_name = bucket
            .as_ref()
            .and_then(|id| known_buckets.iter().find(|known| &known.id == id))
            .map(|known| known.name.clone());
        Ok(BossResult::Memory {
            buckets: bucket_list,
            overview,
            notes,
            compression,
            recorded,
            proposal,
            retracted,
            bucket,
            bucket_name,
            migration,
            feed,
        })
    }

    /// A session-start render of one project bucket's compacted overview for
    /// the daemon's context injection — `None` when the engine store, the
    /// bucket, or its notes do not exist. Read-only by contract: content
    /// operations materialize project buckets on first touch; this never
    /// does.
    pub fn project_memory_digest(&self, project: &Path) -> Option<String> {
        let engine = self.root.join("files/memory-engine");
        if !engine.join("buckets").is_dir() {
            return None;
        }
        let store = waku_memory_engine::buckets::BucketStore::open(engine).ok()?;
        let bucket_id = project_bucket_id(project);
        let known = store.list_buckets().ok()?;
        if !known.iter().any(|bucket| bucket.id == bucket_id) {
            return None;
        }
        let access = waku_memory_engine::buckets::BucketAccess {
            buckets: known,
            grants: Vec::new(),
            boss: true,
        };
        let overview = store.overview(&access, "daemon", &bucket_id).ok()?;
        if overview.items.is_empty() {
            return None;
        }
        use waku_memory_engine::buckets::{NoteKind, OverviewItem};
        let oneline = |text: &str| {
            waku_protocol::model::truncate_chars(
                &text.lines().collect::<Vec<_>>().join(" "),
                MEMORY_DIGEST_ITEM_CAP,
            )
        };
        let mut body = String::new();
        let mut shown = 0;
        for item in &overview.items {
            let line = match item {
                OverviewItem::Note { note } => format!(
                    "- note {} ({}): {}",
                    note.sequence,
                    match note.kind {
                        NoteKind::Fact => "fact",
                        NoteKind::Observation => "observation",
                        NoteKind::Question => "question",
                    },
                    oneline(&note.text)
                ),
                OverviewItem::Summary { summary } => format!(
                    "- notes {}–{} (summary): {}",
                    summary.start,
                    summary.end,
                    oneline(&summary.text)
                ),
            };
            if shown > 0 && body.len() + line.len() + 1 > MEMORY_DIGEST_CAP {
                break;
            }
            body.push_str(&line);
            body.push('\n');
            shown += 1;
        }
        let omitted = overview.items.len() - shown;
        if omitted > 0 {
            body.push_str(&format!("- …{omitted} more entries omitted\n"));
        }
        if let Some(request) = &overview.compression {
            body.push_str(&format!(
                "- a summary for notes {}–{} is owed; `memory summary` submits one\n",
                request.start, request.end
            ));
        }
        Some(body.trim_end().to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use waku_protocol::boss::BossOperation;
    use waku_protocol::boss::EmployeeGoal;
    use waku_protocol::boss::MemoryOperation;

    fn confirm_proposal(
        service: &BossService,
        caller: Option<Uuid>,
        project: Option<PathBuf>,
        result: BossResult,
    ) -> BossResult {
        let BossResult::Memory {
            proposal: Some(proposal),
            recorded: None,
            ..
        } = result
        else {
            panic!("record must propose without saving");
        };
        let proposal_id = serde_json::from_value(proposal["id"].clone()).unwrap();
        service
            .memory(caller, project, MemoryOperation::Confirm { proposal_id })
            .unwrap()
    }

    #[test]
    fn reset_data_requires_human_review_and_preserves_shared_storage() {
        use waku_memory_engine::buckets::{Bucket, BucketAccess, BucketStore, NoteKind};
        use waku_protocol::instruction_pins::{InstructionPin, InstructionPinState};

        let root = std::env::temp_dir().join(format!("boss-reset-{}", Uuid::new_v4()));
        let service = BossService::open(root.clone()).unwrap();
        let store = BucketStore::open(root.join("files/memory-engine")).unwrap();
        let buckets = ["private", "shared", "project"].map(|name| Bucket {
            id: name.into(),
            name: name.into(),
            purpose: String::new(),
            project_id: (name == "project").then(|| name.into()),
        });
        let access = BucketAccess {
            buckets: buckets.to_vec(),
            boss: true,
            ..Default::default()
        };
        for bucket in &buckets {
            store.create_bucket(bucket).unwrap();
            store
                .insert(
                    &access,
                    "boss",
                    &bucket.id,
                    NoteKind::Fact,
                    "Fixture note",
                    "fixture",
                )
                .unwrap();
        }
        let project = Uuid::new_v4();
        let custom = Uuid::new_v4();
        service
            .update(|state| {
                let mut persona = seeded_persona(custom, PersonaDefaultRole::Employee);
                persona.name = "Custom fixture".into();
                persona.permissions.bucket_ids.push("shared".into());
                state.personas.push(persona);
                for (project_id, pin_state) in [
                    (None, InstructionPinState::Active),
                    (Some(project), InstructionPinState::Candidate),
                ] {
                    state.instruction_pins.push(InstructionPin {
                        id: Uuid::new_v4(),
                        project_id,
                        state: pin_state,
                        revision: 1,
                        instruction: "Fixture rule".into(),
                        retire_when: "Fixture ends".into(),
                        retire_on: None,
                        source: None,
                        created_at: 0,
                        updated_at: 0,
                        resolution: None,
                    });
                }
                Ok(())
            })
            .unwrap();
        let preview = || {
            let BossResult::ResetDataPreview { preview } = service.reset_data(None, None).unwrap()
            else {
                panic!("expected reset preview");
            };
            preview
        };
        let reviewed = preview();
        assert_eq!(reviewed.memories, 1);
        assert_eq!(reviewed.custom_personas, 1);
        assert_eq!(reviewed.pins.len(), 2);
        assert!(
            service
                .reset_data(Some(Uuid::new_v4()), Some(([true; 3], reviewed.clone())))
                .is_err()
        );
        assert!(
            service
                .reset_data(None, Some(([false; 3], reviewed.clone())))
                .is_err()
        );

        store
            .insert(
                &access,
                "boss",
                "private",
                NoteKind::Fact,
                "New note",
                "new",
            )
            .unwrap();
        assert!(
            service
                .reset_data(None, Some(([true; 3], reviewed)))
                .is_err()
        );
        service
            .reset_data(None, Some(([false, true, false], preview())))
            .unwrap();
        assert_eq!(preview().custom_personas, 1);
        assert_eq!(preview().memories, 2);
        assert!(
            service.document().instruction_pins.iter().all(|pin| {
                pin.state == InstructionPinState::Retired && pin.resolution.is_some()
            })
        );

        service
            .reset_data(None, Some(([true, false, true], preview())))
            .unwrap();
        assert!(
            !service
                .document()
                .personas
                .iter()
                .any(|persona| persona.id == custom)
        );
        assert_eq!(service.document().instruction_pins.len(), 2);
        assert_eq!(store.notes(&access, "boss", "project").unwrap().len(), 1);
        assert_eq!(store.notes(&access, "boss", "shared").unwrap().len(), 1);
        assert!(store.notes(&access, "boss", "private").unwrap().is_empty());
        drop(service);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn memory_proposals_are_invisible_until_confirmed_and_retries_do_not_reinsert() {
        let root = std::env::temp_dir().join(format!("boss-memory-proposal-{}", Uuid::new_v4()));
        let project = root.join("repo");
        fs::create_dir_all(&project).unwrap();
        let service = BossService::open(root.clone()).unwrap();
        let caller = Some(Uuid::new_v4());
        let run = |operation| {
            service
                .memory(caller, Some(project.clone()), operation)
                .unwrap()
        };
        let propose = || {
            run(MemoryOperation::Record {
                bucket: None,
                project: None,
                kind: waku_protocol::boss::MemoryNoteKind::Observation,
                text: "Pinned dependency X validates CRC only when its reader reaches EOF.".into(),
                retry_key: "crc-observation".into(),
            })
        };
        let BossResult::Memory {
            proposal: Some(proposal),
            recorded: None,
            compression: None,
            ..
        } = propose()
        else {
            panic!("a proposal is not a recorded note");
        };
        assert!(
            proposal["review"]
                .as_str()
                .unwrap()
                .contains("Not saved to memory")
        );
        assert!(
            proposal["review"]
                .as_str()
                .unwrap()
                .contains("standing instructions")
        );
        let id: Uuid = serde_json::from_value(proposal["id"].clone()).unwrap();
        let BossResult::Memory {
            proposal: Some(retry),
            ..
        } = propose()
        else {
            panic!()
        };
        assert_eq!(retry["id"], proposal["id"]);
        assert!(service.project_memory_digest(&project).is_none());
        let BossResult::Memory { notes, .. } = run(MemoryOperation::Scan {
            bucket: None,
            project: None,
            query: "CRC".into(),
        }) else {
            panic!()
        };
        assert!(notes.is_empty());
        let BossResult::Memory {
            feed: Some(feed), ..
        } = run(MemoryOperation::Feed)
        else {
            panic!()
        };
        assert!(feed["records"].as_array().unwrap().is_empty());
        assert!(
            service
                .memory(
                    Some(Uuid::new_v4()),
                    Some(project.clone()),
                    MemoryOperation::Confirm { proposal_id: id }
                )
                .is_err()
        );
        let BossResult::Memory {
            recorded: Some(note),
            ..
        } = run(MemoryOperation::Confirm { proposal_id: id })
        else {
            panic!()
        };
        assert_eq!(note["text"], proposal["text"]);
        assert_eq!(note["kind"], proposal["kind"]);
        let BossResult::Memory {
            recorded: Some(retried),
            ..
        } = run(MemoryOperation::Confirm { proposal_id: id })
        else {
            panic!()
        };
        assert_eq!(retried["id"], note["id"]);
        run(MemoryOperation::Retract {
            bucket: None,
            project: None,
            note_id: note["id"].as_str().unwrap().into(),
            session: None,
        });
        run(MemoryOperation::Confirm { proposal_id: id });
        assert!(
            service.project_memory_digest(&project).is_none(),
            "confirm retry must not undo a retraction"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn memory_confirmation_rechecks_access_and_rejects_replaced_expired_or_restarted_proposals() {
        let root = std::env::temp_dir().join(format!("boss-memory-confirm-{}", Uuid::new_v4()));
        let project = root.join("repo");
        let other = root.join("other");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&other).unwrap();
        let service = BossService::open(root.clone()).unwrap();
        let caller = Some(Uuid::new_v4());
        let propose = |text: &str| {
            let BossResult::Memory {
                proposal: Some(proposal),
                ..
            } = service
                .memory(
                    caller,
                    Some(project.clone()),
                    MemoryOperation::Record {
                        bucket: None,
                        project: None,
                        kind: waku_protocol::boss::MemoryNoteKind::Fact,
                        text: text.into(),
                        retry_key: text.into(),
                    },
                )
                .unwrap()
            else {
                panic!()
            };
            serde_json::from_value::<Uuid>(proposal["id"].clone()).unwrap()
        };
        let old = propose("first candidate");
        let id = propose("revised candidate");
        assert!(
            service
                .memory(
                    caller,
                    Some(project.clone()),
                    MemoryOperation::Confirm { proposal_id: old }
                )
                .is_err()
        );
        assert!(
            service
                .memory(
                    caller,
                    Some(other),
                    MemoryOperation::Confirm { proposal_id: id }
                )
                .unwrap_err()
                .to_string()
                .contains("access denied")
        );
        service
            .memory_proposals
            .lock()
            .get_mut(&caller)
            .unwrap()
            .created -= MEMORY_PROPOSAL_TTL;
        assert!(
            service
                .memory(
                    caller,
                    Some(project.clone()),
                    MemoryOperation::Confirm { proposal_id: id }
                )
                .is_err()
        );
        let id = propose("restart candidate");
        let restarted = BossService::open(root.clone()).unwrap();
        assert!(
            restarted
                .memory(
                    caller,
                    Some(project.clone()),
                    MemoryOperation::Confirm { proposal_id: id }
                )
                .is_err()
        );
        assert!(restarted.project_memory_digest(&project).is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn project_bucket_is_automatic_and_other_buckets_require_an_explicit_grant() {
        let root = std::env::temp_dir().join(format!("boss-buckets-{}", Uuid::new_v4()));
        let service = BossService::open(root.clone()).unwrap();
        let boss = Uuid::new_v4();
        service
            .update(|state| {
                state.session_id = Some(boss);
                Ok(())
            })
            .unwrap();
        let create = |name: &str| {
            let BossResult::Memory { buckets, .. } = service
                .handle(
                    Some(boss),
                    BossOperation::Memory {
                        operation: MemoryOperation::CreateBucket {
                            name: name.into(),
                            purpose: String::new(),
                        },
                    },
                )
                .unwrap()
            else {
                panic!("create bucket returns metadata")
            };
            buckets.into_iter().next().unwrap()["id"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let shared = create("Shared");
        let private = create("Private");
        let persona = service.document().personas[0].id;
        let mut employee = service
            .prepare_employee(
                boss,
                Some(persona),
                "Review".into(),
                None,
                false,
                EmployeeGoal::Actor,
                None,
            )
            .unwrap();
        employee.permissions.bucket_ids.push(shared.clone());
        let employee_id = employee.session_id;
        service
            .update(|state| {
                state.employees.push(employee);
                Ok(())
            })
            .unwrap();
        let project = root.join("repo");
        fs::create_dir_all(&project).unwrap();
        service.set_project_context(employee_id, project);

        let BossResult::Memory { buckets, .. } = service
            .handle(
                Some(employee_id),
                BossOperation::Memory {
                    operation: MemoryOperation::ListBuckets,
                },
            )
            .unwrap()
        else {
            panic!("list buckets returns visible metadata")
        };
        assert!(buckets.iter().any(|bucket| bucket["id"] == shared));
        assert!(!buckets.iter().any(|bucket| bucket["id"] == private));
        let project_bucket = buckets
            .iter()
            .find(|bucket| bucket["projectId"].as_str().is_some())
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let BossResult::Memory {
            proposal: Some(note),
            ..
        } = service
            .handle(
                Some(employee_id),
                BossOperation::Memory {
                    operation: MemoryOperation::Record {
                        bucket: Some(project_bucket),
                        project: None,
                        kind: waku_protocol::boss::MemoryNoteKind::Fact,
                        text: "Project access needs no special grant".into(),
                        retry_key: "project-note".into(),
                    },
                },
            )
            .unwrap()
        else {
            panic!("employee can write to its project bucket")
        };
        assert_eq!(note["text"], "Project access needs no special grant");
        assert!(
            service
                .handle(
                    Some(employee_id),
                    BossOperation::Memory {
                        operation: MemoryOperation::Overview {
                            bucket: Some(private),
                            project: None,
                        }
                    },
                )
                .unwrap_err()
                .to_string()
                .contains("access denied")
        );
        assert!(
            service
                .handle(
                    Some(employee_id),
                    BossOperation::Memory {
                        operation: MemoryOperation::CreateBucket {
                            name: "Forbidden".into(),
                            purpose: String::new()
                        }
                    },
                )
                .unwrap_err()
                .to_string()
                .contains("only the Boss")
        );
        fs::remove_dir_all(root).unwrap();
    }

    /// `project` resolves registered names and absolute roots to the
    /// project bucket; an absent selector lands on the caller's project.
    #[test]
    fn project_memory_resolves_names_paths_and_the_callers_own_project() {
        let root = std::env::temp_dir().join(format!("boss-project-memory-{}", Uuid::new_v4()));
        let service = BossService::open(root.clone()).unwrap();
        let boss = Uuid::new_v4();
        service
            .update(|state| {
                state.session_id = Some(boss);
                Ok(())
            })
            .unwrap();
        let own = root.join("own-repo");
        let foreign = root.join("foreign-repo");
        fs::create_dir_all(&own).unwrap();
        fs::create_dir_all(&foreign).unwrap();
        let registered = |name: &str, path: &Path| waku_protocol::model::Project {
            id: Uuid::new_v4(),
            name: name.into(),
            path: path.to_path_buf(),
            bookmark: None,
            created_at: 0,
            temporary: false,
            starred: false,
            submissions_enabled: false,
            qa_branch: None,
            friend_peer_id: None,
            kind: None,
            resolved_name: None,
        };
        let catalog = vec![
            registered("own-repo", &own),
            registered("foreign-repo", &foreign),
        ];
        service.set_project_catalog(std::sync::Arc::new(move || catalog.clone()));
        let persona = service.document().personas[0].id;
        let employee = service
            .prepare_employee(
                boss,
                Some(persona),
                "Review".into(),
                None,
                false,
                EmployeeGoal::Actor,
                None,
            )
            .unwrap();
        let employee_id = employee.session_id;
        service
            .update(|state| {
                state.employees.push(employee);
                Ok(())
            })
            .unwrap();
        service.set_project_context(employee_id, own.clone());

        // No selector writes to the employee's assigned project bucket.
        let BossResult::Memory {
            bucket: Some(echoed),
            ..
        } = service
            .handle(
                Some(employee_id),
                BossOperation::Memory {
                    operation: MemoryOperation::Record {
                        bucket: None,
                        project: None,
                        kind: waku_protocol::boss::MemoryNoteKind::Fact,
                        text: "default bucket".into(),
                        retry_key: "default-1".into(),
                    },
                },
            )
            .unwrap()
        else {
            panic!("an unqualified record lands in the employee's project bucket")
        };
        assert_eq!(echoed, project_bucket_id(&own));

        // A registered project name resolves case-insensitively to the same
        // bucket — here the employee's own.
        let BossResult::Memory {
            bucket: Some(echoed),
            ..
        } = service
            .handle(
                Some(employee_id),
                BossOperation::Memory {
                    operation: MemoryOperation::Overview {
                        bucket: None,
                        project: Some("Own-Repo".into()),
                    },
                },
            )
            .unwrap()
        else {
            panic!("a project name resolves to its shared bucket")
        };
        assert_eq!(echoed, project_bucket_id(&own));

        // A foreign project stays out of the employee's reach — resolving it
        // does not mint or grant the bucket.
        assert!(
            service
                .handle(
                    Some(employee_id),
                    BossOperation::Memory {
                        operation: MemoryOperation::Overview {
                            bucket: None,
                            project: Some("foreign-repo".into()),
                        },
                    },
                )
                .unwrap_err()
                .to_string()
                .contains("unknown memory bucket")
        );

        // The boss reaches any registered project by name or by absolute
        // path; the first touch materializes the bucket for both spellings.
        for reference in [
            "foreign-repo".to_owned(),
            foreign.to_string_lossy().into_owned(),
        ] {
            let BossResult::Memory {
                bucket: Some(echoed),
                ..
            } = service
                .handle(
                    Some(boss),
                    BossOperation::Memory {
                        operation: MemoryOperation::Overview {
                            bucket: None,
                            project: Some(reference),
                        },
                    },
                )
                .unwrap()
            else {
                panic!("the boss resolves a project reference to its bucket")
            };
            assert_eq!(echoed, project_bucket_id(&foreign));
        }

        // Misspellings and ambiguous selectors fail loudly.
        assert!(
            service
                .handle(
                    Some(boss),
                    BossOperation::Memory {
                        operation: MemoryOperation::Overview {
                            bucket: None,
                            project: Some("nope".into()),
                        },
                    },
                )
                .unwrap_err()
                .to_string()
                .contains("unknown to the daemon")
        );
        assert!(
            service
                .handle(
                    Some(boss),
                    BossOperation::Memory {
                        operation: MemoryOperation::Overview {
                            bucket: Some("project-x".into()),
                            project: Some("own-repo".into()),
                        },
                    },
                )
                .unwrap_err()
                .to_string()
                .contains("not both")
        );
        assert!(
            service
                .handle(
                    Some(boss),
                    BossOperation::Memory {
                        operation: MemoryOperation::Overview {
                            bucket: None,
                            project: None,
                        },
                    },
                )
                .unwrap_err()
                .to_string()
                .contains("needs a bucket or a project")
        );
        fs::remove_dir_all(root).unwrap();
    }

    /// An ordinary task agent — a caller outside the roster — reaches the
    /// project bucket the daemon resolved for its session, and nothing
    /// else: named buckets stay boss-owned, bucket creation stays a boss
    /// operation, and a session with no resolved project has no default.
    #[test]
    fn task_agent_memory_scopes_to_its_own_project() {
        let root = std::env::temp_dir().join(format!("boss-task-memory-{}", Uuid::new_v4()));
        let service = BossService::open(root.clone()).unwrap();
        let boss = Uuid::new_v4();
        service
            .update(|state| {
                state.session_id = Some(boss);
                Ok(())
            })
            .unwrap();
        let BossResult::Memory { buckets, .. } = service
            .handle(
                Some(boss),
                BossOperation::Memory {
                    operation: MemoryOperation::CreateBucket {
                        name: "Private".into(),
                        purpose: String::new(),
                    },
                },
            )
            .unwrap()
        else {
            panic!("create bucket returns metadata")
        };
        let private = buckets[0]["id"].as_str().unwrap().to_owned();

        let own = root.join("own-repo");
        fs::create_dir_all(&own).unwrap();
        let agent = Uuid::new_v4();

        // No selector lands on the session's project bucket — the
        // daemon-resolved path stands in for `set_project_context`.
        let BossResult::Memory {
            bucket: Some(echoed),
            proposal: Some(note),
            ..
        } = service
            .memory(
                Some(agent),
                Some(own.clone()),
                MemoryOperation::Record {
                    bucket: None,
                    project: None,
                    kind: waku_protocol::boss::MemoryNoteKind::Fact,
                    text: "the formatter runs through `just fmt`".into(),
                    retry_key: "task-note".into(),
                },
            )
            .unwrap()
        else {
            panic!("a task agent writes to its session's project bucket")
        };
        assert_eq!(echoed, project_bucket_id(&own));
        assert_eq!(note["text"], "the formatter runs through `just fmt`");

        // `buckets` lists only what the grant reaches.
        let BossResult::Memory { buckets, .. } = service
            .memory(Some(agent), Some(own.clone()), MemoryOperation::ListBuckets)
            .unwrap()
        else {
            panic!("list returns the visible buckets")
        };
        assert!(buckets.iter().any(|bucket| bucket["id"] == echoed));
        assert!(!buckets.iter().any(|bucket| bucket["id"] == private));

        // The same ACL gate applies to explicitly named buckets.
        assert!(
            service
                .memory(
                    Some(agent),
                    Some(own.clone()),
                    MemoryOperation::Overview {
                        bucket: Some(private),
                        project: None,
                    },
                )
                .unwrap_err()
                .to_string()
                .contains("access denied")
        );
        assert!(
            service
                .memory(
                    Some(agent),
                    Some(own.clone()),
                    MemoryOperation::CreateBucket {
                        name: "Nope".into(),
                        purpose: String::new(),
                    },
                )
                .unwrap_err()
                .to_string()
                .contains("only the Boss")
        );

        // A session without a resolved project has no default bucket.
        assert!(
            service
                .memory(
                    Some(Uuid::new_v4()),
                    None,
                    MemoryOperation::Overview {
                        bucket: None,
                        project: None,
                    },
                )
                .unwrap_err()
                .to_string()
                .contains("needs a bucket or a project")
        );
        fs::remove_dir_all(root).unwrap();
    }

    /// The session-start digest renders the project bucket's compacted
    /// overview — never a raw log — and renders nothing while the store,
    /// the bucket, or its notes are absent.
    #[test]
    fn project_memory_digest_renders_the_bounded_overview() {
        let root = std::env::temp_dir().join(format!("boss-memory-digest-{}", Uuid::new_v4()));
        let service = BossService::open(root.clone()).unwrap();
        let boss = Uuid::new_v4();
        service
            .update(|state| {
                state.session_id = Some(boss);
                Ok(())
            })
            .unwrap();
        let project = root.join("repo");
        fs::create_dir_all(&project).unwrap();
        let foreign = root.join("foreign");
        fs::create_dir_all(&foreign).unwrap();

        // No store, no bucket, no notes — nothing renders, and nothing is
        // materialized as a side effect.
        assert!(service.project_memory_digest(&project).is_none());
        assert!(!root.join("files/memory-engine").exists());

        for (index, text) in [
            "the formatter runs through `just fmt`",
            "the API key lives in ~/.config/octane",
        ]
        .iter()
        .enumerate()
        {
            let result = service
                .handle(
                    Some(boss),
                    BossOperation::Memory {
                        operation: MemoryOperation::Record {
                            bucket: None,
                            project: Some(project.to_string_lossy().into_owned()),
                            kind: waku_protocol::boss::MemoryNoteKind::Fact,
                            text: (*text).to_owned(),
                            retry_key: format!("seed-{index}"),
                        },
                    },
                )
                .unwrap();
            confirm_proposal(&service, Some(boss), None, result);
        }

        let digest = service.project_memory_digest(&project).unwrap();
        assert!(digest.contains("the formatter runs through `just fmt`"));
        assert!(digest.contains("the API key lives in ~/.config/octane"));
        // Two unsummarized notes owe a compression — the digest names it.
        assert!(digest.contains("summary for notes 1–2 is owed"));

        // A foreign project never materialized a bucket — nothing renders.
        assert!(service.project_memory_digest(&foreign).is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_memory_migration_is_inspectable_additive_and_idempotent() {
        let root = std::env::temp_dir().join(format!("boss-memory-import-{}", Uuid::new_v4()));
        let service = BossService::open(root.clone()).unwrap();
        let boss = Uuid::new_v4();
        service
            .update(|state| {
                state.session_id = Some(boss);
                Ok(())
            })
            .unwrap();
        let BossResult::Memory { buckets, .. } = service
            .handle(
                Some(boss),
                BossOperation::Memory {
                    operation: MemoryOperation::CreateBucket {
                        name: "Imported notes".into(),
                        purpose: String::new(),
                    },
                },
            )
            .unwrap()
        else {
            panic!("bucket creation returns metadata")
        };
        let bucket = buckets[0]["id"].as_str().unwrap().to_owned();
        let memory_dir = root.join("files/memory/work");
        let engine_dir = root.join("files/memory-engine/scopes/old/collections/work/topics/topic");
        fs::create_dir_all(&memory_dir).unwrap();
        fs::create_dir_all(&engine_dir).unwrap();
        fs::write(
            memory_dir.join("MEMORY.md"),
            "# Old memory\n\nRelease branch is dev.",
        )
        .unwrap();
        fs::write(
            engine_dir.join("note.md"),
            "---\ntitle: Branch\n---\nThe default QA branch is dev.",
        )
        .unwrap();

        let migrate = |dry_run| {
            service.handle(
                None,
                BossOperation::Memory {
                    operation: MemoryOperation::MigrateLegacy {
                        bucket: bucket.clone(),
                        source: "boss".into(),
                        dry_run,
                    },
                },
            )
        };
        let BossResult::Memory {
            migration: Some(preview),
            ..
        } = migrate(true).unwrap()
        else {
            panic!("dry run returns an inspectable migration report")
        };
        assert!(preview.dry_run);
        assert_eq!(preview.imported, 0);
        assert_eq!(preview.candidates.len(), 2);
        assert!(
            preview
                .candidates
                .iter()
                .any(|candidate| candidate.text.contains("Release branch is dev"))
        );
        assert!(
            fs::read_to_string(memory_dir.join("MEMORY.md"))
                .unwrap()
                .contains("Release branch is dev")
        );

        assert!(
            service
                .handle(
                    Some(boss),
                    BossOperation::Memory {
                        operation: MemoryOperation::MigrateLegacy {
                            bucket: bucket.clone(),
                            source: "boss".into(),
                            dry_run: false
                        },
                    }
                )
                .unwrap_err()
                .to_string()
                .contains("human-only")
        );

        let BossResult::Memory {
            migration: Some(imported),
            ..
        } = migrate(false).unwrap()
        else {
            panic!("import returns an inspectable report")
        };
        assert_eq!(imported.imported, 2);
        assert!(engine_dir.join("note.md").is_file());
        let BossResult::Memory { notes, .. } = service
            .handle(
                Some(boss),
                BossOperation::Memory {
                    operation: MemoryOperation::Scan {
                        bucket: Some(bucket.clone()),
                        project: None,
                        query: "dev".into(),
                    },
                },
            )
            .unwrap()
        else {
            panic!("scan returns original bucket notes")
        };
        assert_eq!(notes.len(), 2);
        migrate(false).unwrap();
        let BossResult::Memory { notes, .. } = service
            .handle(
                Some(boss),
                BossOperation::Memory {
                    operation: MemoryOperation::Scan {
                        bucket: Some(bucket.clone()),
                        project: None,
                        query: "dev".into(),
                    },
                },
            )
            .unwrap()
        else {
            panic!("scan returns original bucket notes")
        };
        assert_eq!(
            notes.len(),
            2,
            "retrying migration does not duplicate records"
        );
        let project = root.join("repo");
        let project_memory = project.join(".goddard/memory");
        fs::create_dir_all(&project_memory).unwrap();
        fs::write(
            project_memory.join("MEMORY.md"),
            "Project memory survives worktree cleanup.",
        )
        .unwrap();
        let BossResult::Memory {
            migration: Some(project_preview),
            ..
        } = service
            .handle(
                Some(boss),
                BossOperation::Memory {
                    operation: MemoryOperation::MigrateLegacy {
                        bucket: bucket.clone(),
                        source: project.to_string_lossy().into_owned(),
                        dry_run: true,
                    },
                },
            )
            .unwrap()
        else {
            panic!("project dry run returns an inspectable report")
        };
        assert_eq!(project_preview.candidates.len(), 1);
        assert!(project_memory.join("MEMORY.md").is_file());
        fs::remove_dir_all(root).unwrap();
    }
}

impl BossService {
    pub(super) fn reset_data(
        &self,
        caller: Option<Uuid>,
        reset: Option<([bool; 3], waku_protocol::boss::BossResetPreview)>,
    ) -> anyhow::Result<BossResult> {
        use waku_memory_engine::buckets::{BucketAccess, BucketStore};
        use waku_protocol::{
            boss::{BossResetPinScope, BossResetPreview},
            instruction_pins::{InstructionPinResolution, InstructionPinState},
        };

        anyhow::ensure!(caller.is_none(), "only a human can reset Boss data");
        self.with_operation_lock(|| {
            // Memory writes and confirmation share this guard with reset.
            let mut proposals = self.memory_proposals.lock();
            let state = self.document();
            let store = BucketStore::open(self.root.join("files/memory-engine"))?;
            let private = store.list_buckets()?.into_iter().filter(|bucket| {
                bucket.project_id.is_none()
                    && !state.personas.iter().any(|persona| persona.permissions.bucket_ids.contains(&bucket.id))
                    && !state.employees.iter().chain(state.retired_employees.iter())
                        .any(|employee| employee.permissions.bucket_ids.contains(&bucket.id))
            }).collect::<Vec<_>>();
            let access = BucketAccess { buckets: private.clone(), boss: true, ..Default::default() };
            let mut version = Sha256::new();
            version.update(state.identity.id.as_bytes());
            let mut memories = 0;
            for bucket in &private {
                version.update(bucket.id.as_bytes());
                for note in store.notes(&access, "boss", &bucket.id)? {
                    version.update(note.id.as_bytes());
                    memories += 1;
                }
            }
            let mut scopes = BTreeMap::new();
            for pin in &state.instruction_pins {
                let scope = scopes.entry(pin.project_id).or_insert(BossResetPinScope {
                    project_id: pin.project_id, active: 0, pending: 0,
                });
                match pin.state {
                    InstructionPinState::Active => scope.active += 1,
                    InstructionPinState::Candidate => scope.pending += 1,
                    _ => {}
                }
            }
            let preview = BossResetPreview {
                revision: state.revision,
                default_personas: PersonaDefaultRole::ALL.len(),
                custom_personas: state.personas.iter().filter(|p| state.persona_default_role(p.id).is_none()).count(),
                pins: scopes.into_values().filter(|scope| scope.active + scope.pending > 0).collect(),
                memories,
                memory_version: format!("{:x}", version.finalize()),
            };
            let Some(([personas, instructions, memories], reviewed)) = reset else {
                return Ok(BossResult::ResetDataPreview { preview });
            };
            anyhow::ensure!(personas || instructions || memories, "select at least one category");
            anyhow::ensure!(reviewed == preview, "Boss data changed. Open reset again to review the current counts.");
            self.update(|state| {
                anyhow::ensure!(
                    state.revision == reviewed.revision,
                    "Boss data changed during reset"
                );
                if personas {
                    reset_personas(state);
                }
                if instructions {
                    let now = waku_protocol::model::unix_time();
                    for pin in &mut state.instruction_pins {
                        let evidence = match pin.state {
                            InstructionPinState::Active => {
                                "Released by the human through Reset Boss data"
                            }
                            InstructionPinState::Candidate => {
                                "Suggestion dismissed by the human through Reset Boss data"
                            }
                            _ => continue,
                        };
                        pin.state = InstructionPinState::Retired;
                        pin.revision += 1;
                        pin.updated_at = now;
                        pin.resolution = Some(InstructionPinResolution {
                            at: now,
                            evidence: evidence.into(),
                            superseded_by: None,
                        });
                    }
                }
                if memories {
                    for bucket in &private {
                        store.erase_notes(bucket).context(
                            "Could not finish erasing Boss memories. Review the current counts before retrying.",
                        )?;
                        proposals.retain(|_, proposal| proposal.bucket != bucket.id);
                    }
                }
                Ok(())
            })?;
            Ok(BossResult::Saved)
        })
    }
}

fn reset_personas(state: &mut BossState) {
    let mut personas = Vec::new();
    for &role in PersonaDefaultRole::ALL {
        let id = state.default_persona_id(role).unwrap_or_else(Uuid::new_v4);
        let mut seed = seeded_persona(id, role);
        match role {
            PersonaDefaultRole::Boss => seed.permissions.summon_employees = true,
            PersonaDefaultRole::Employee => state.employee_persona_id = Some(id),
            _ => {
                state.specialist_persona_ids.insert(role, id);
            }
        }
        personas.push(seed);
        *state.persona_defaults.get_mut(role) = current_persona_default_state(role);
    }
    state.personas = personas;
    state.persona_default_notice = None;
}
