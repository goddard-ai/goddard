//! Read-only inspection of the checkout bound to a scoped agent credential.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context as _, ensure};
use cap_std::{ambient_authority, fs::Dir};
use git2::{
    DiffFormat, DiffOptions, ErrorCode, Repository, RepositoryOpenFlags, Status, StatusOptions,
};
use globset::Glob;
use regex::Regex;
use uuid::Uuid;
use waku_protocol::{ResponsePayload, WorkspaceInspection};

use super::{WakuBackend, validate_workspace_relative_path};

const MAX_OUTPUT_BYTES: usize = 48 * 1024;
const MAX_FILE_BYTES: usize = 512 * 1024;
const MAX_SCAN_BYTES: usize = 32 * 1024 * 1024;
const MAX_SCAN_ENTRIES: usize = 20_000;
const MAX_READ_LINES: u32 = 200;

impl WakuBackend {
    pub(super) fn agent_workspace_inspect(
        &self,
        agent: Option<Uuid>,
        operation: WorkspaceInspection,
    ) -> anyhow::Result<ResponsePayload> {
        let caller = agent.context("workspace inspection requires a scoped agent session")?;
        ensure!(
            !self.boss.is_boss(caller) && !self.boss.is_chat_coordinator(caller),
            "the boss delegates codebase research to employees"
        );
        // Boss assignments receive scoped tools independently of the setting
        // that enables agent commands for ordinary tasks.
        if !self.boss.is_managed(caller) {
            self.require_agent_tools()?;
        }
        self.boss.require_active(caller)?;
        ensure!(
            self.agent.has_surface(caller),
            "this session has no local workspace tools"
        );
        // The runtime records the assigned checkout before provider-specific
        // launch code can substitute a private working directory.
        let root = self
            .sessions
            .lock()
            .get(&caller)
            .map(|runtime| runtime.cwd.clone())
            .context("this session has no local workspace")?;
        let output = inspect(&root, operation)?;
        Ok(ResponsePayload::AgentWorkspaceInspection {
            text: output.text,
            truncated: output.truncated,
        })
    }
}

#[derive(Default)]
struct Output {
    text: String,
    truncated: bool,
}

impl Output {
    fn push(&mut self, text: &str) -> bool {
        let available = MAX_OUTPUT_BYTES - self.text.len();
        if text.len() > available {
            self.text
                .push_str(&text[..text.floor_char_boundary(available)]);
            self.truncated = true;
            return false;
        }
        self.text.push_str(text);
        true
    }
}

fn inspect(root: &Path, operation: WorkspaceInspection) -> anyhow::Result<Output> {
    let root = dunce::canonicalize(root).context("the assigned workspace is unavailable")?;
    let dir = Dir::open_ambient_dir(&root, ambient_authority())?;
    let mut output = Output::default();
    match operation {
        WorkspaceInspection::Files { glob, path } => {
            let glob = glob
                .as_deref()
                .map(|pattern| {
                    ensure!(pattern.len() <= 1024, "the glob is too long");
                    Ok::<_, anyhow::Error>(Glob::new(pattern)?.compile_matcher())
                })
                .transpose()?;
            visit_files(&root, &dir, path.as_deref(), &mut output, |path, output| {
                if glob.as_ref().is_none_or(|glob| glob.is_match(path)) {
                    output.push(&format!("{}\n", path.display()));
                }
                Ok(true)
            })?;
        }
        WorkspaceInspection::Grep { pattern, path } => {
            ensure!(
                !pattern.is_empty() && pattern.len() <= 1024,
                "provide a regex of 1 to 1024 bytes"
            );
            let pattern = Regex::new(&pattern).context("invalid search regex")?;
            let mut remaining = MAX_SCAN_BYTES;
            visit_files(&root, &dir, path.as_deref(), &mut output, |path, output| {
                let (bytes, clipped) = read_bytes(&dir, path)?;
                remaining = remaining.saturating_sub(bytes.len());
                output.truncated |= clipped;
                if let Some(text) = text_file(&bytes, clipped) {
                    for (line, content) in text.lines().enumerate() {
                        if pattern.is_match(content)
                            && !output.push(&format!(
                                "{}:{}:{}\n",
                                path.display(),
                                line + 1,
                                content
                            ))
                        {
                            return Ok(false);
                        }
                    }
                }
                Ok(remaining > 0)
            })?;
        }
        WorkspaceInspection::Read { path, lines } => {
            let path = resolved_path(&dir, &path)?;
            let default_range = lines.is_none();
            let [first, last] = lines.unwrap_or([1, MAX_READ_LINES]);
            ensure!(
                first > 0 && last >= first && last - first < MAX_READ_LINES,
                "provide an inclusive line range of up to {MAX_READ_LINES} lines starting at 1 or later"
            );
            let (bytes, clipped) = read_bytes(&dir, &path)?;
            let text = text_file(&bytes, clipped).context("the path is not a UTF-8 text file")?;
            let mut lines = text.lines().enumerate().skip((first - 1) as usize);
            for (index, content) in lines.by_ref().take((last - first + 1) as usize) {
                if !output.push(&format!("{}\t{}\n", index + 1, content)) {
                    break;
                }
            }
            output.truncated |= clipped || (default_range && lines.next().is_some());
        }
        WorkspaceInspection::Status => status(&open_repo(&root)?, &mut output)?,
        WorkspaceInspection::Diff { path } => {
            diff(&open_repo(&root)?, path.as_deref(), &mut output)?
        }
    }
    Ok(output)
}

fn relative_path(path: &str) -> anyhow::Result<PathBuf> {
    ensure!(
        path.len() <= 4096 && !path.contains(':') && !path.chars().any(char::is_control),
        "invalid workspace path"
    );
    let path = validate_workspace_relative_path(Path::new(path))
        .context("paths must be relative to the assigned workspace")?;
    ensure!(
        path.components().all(|part| {
            !part
                .as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(".git")
        }),
        "Git metadata is outside workspace inspection"
    );
    Ok(path)
}

fn resolved_path(dir: &Dir, path: &str) -> anyhow::Result<PathBuf> {
    let path = relative_path(path)?;
    let resolved = dir
        .canonicalize(&path)
        .context("workspace path cannot be resolved inside the assigned workspace")?;
    relative_path(&resolved.to_string_lossy())
}

fn read_bytes(dir: &Dir, path: &Path) -> anyhow::Result<(Vec<u8>, bool)> {
    ensure!(
        dir.symlink_metadata(path)?.is_file(),
        "workspace path must be a regular file"
    );
    let mut options = cap_std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = dir.open_with(path, &options)?;
    ensure!(
        file.metadata()?.is_file(),
        "workspace path must be a regular file"
    );
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let clipped = bytes.len() > MAX_FILE_BYTES;
    bytes.truncate(MAX_FILE_BYTES);
    Ok((bytes, clipped))
}

fn text_file(bytes: &[u8], clipped: bool) -> Option<&str> {
    if bytes.contains(&0) {
        return None;
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => Some(text),
        Err(error) if clipped && error.error_len().is_none() => {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).ok()
        }
        Err(_) => None,
    }
}

fn visit_files(
    root: &Path,
    dir: &Dir,
    path: Option<&str>,
    output: &mut Output,
    mut visit: impl FnMut(&Path, &mut Output) -> anyhow::Result<bool>,
) -> anyhow::Result<()> {
    let start = resolved_path(dir, path.unwrap_or("."))?;
    if dir.symlink_metadata(&start)?.is_file() {
        if !visit(&start, output)? {
            output.truncated = true;
        }
        return Ok(());
    }
    let repo = open_repo(root).ok();
    let deadline = Instant::now() + Duration::from_secs(3);
    let entries = dir.read_dir(&start)?;
    // Git's ignore API expects root-relative names without a leading `./`.
    let relative_start = if start == Path::new(".") {
        PathBuf::new()
    } else {
        start
    };
    let mut stack = vec![(relative_start, entries)];
    let mut visited = 0;
    while let Some((parent, entries)) = stack.last_mut() {
        let Some(entry) = entries.next() else {
            stack.pop();
            continue;
        };
        visited += 1;
        if visited > MAX_SCAN_ENTRIES
            || Instant::now() >= deadline
            || output.text.len() == MAX_OUTPUT_BYTES
        {
            output.truncated = true;
            break;
        }
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name();
        if name.to_string_lossy().eq_ignore_ascii_case(".git") {
            continue;
        }
        let path = parent.join(name);
        if repo
            .as_ref()
            .is_some_and(|repo| repo.status_should_ignore(&path).unwrap_or(false))
        {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if let Ok(children) = dir.read_dir(&path) {
                stack.push((path, children));
            }
        } else if kind.is_file() {
            match visit(&path, output) {
                Ok(true) => {}
                Ok(false) => {
                    output.truncated = true;
                    break;
                }
                Err(_) => output.truncated = true,
            }
        }
    }
    Ok(())
}

fn open_repo(root: &Path) -> anyhow::Result<Repository> {
    let repo = Repository::open_ext(
        root,
        RepositoryOpenFlags::NO_SEARCH,
        std::iter::empty::<&Path>(),
    )
    .context("the assigned workspace is not a Git checkout")?;
    let workdir = repo
        .workdir()
        .context("the Git workspace has no working tree")?;
    ensure!(
        dunce::canonicalize(workdir)? == root,
        "Git working tree is outside the assigned workspace"
    );
    Ok(repo)
}

fn status(repo: &Repository, output: &mut Output) -> anyhow::Result<()> {
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .exclude_submodules(true)
        .update_index(false);
    for entry in repo.statuses(Some(&mut options))?.iter() {
        let state = entry.status();
        let label = if state.contains(Status::CONFLICTED) {
            "conflicted"
        } else if state.contains(Status::WT_NEW) {
            "untracked"
        } else {
            let staged = state.intersects(
                Status::INDEX_NEW
                    | Status::INDEX_MODIFIED
                    | Status::INDEX_DELETED
                    | Status::INDEX_RENAMED
                    | Status::INDEX_TYPECHANGE,
            );
            let unstaged = state.intersects(
                Status::WT_MODIFIED
                    | Status::WT_DELETED
                    | Status::WT_RENAMED
                    | Status::WT_TYPECHANGE,
            );
            match (staged, unstaged) {
                (true, true) => "staged, unstaged",
                (true, false) => "staged",
                (false, true) => "unstaged",
                (false, false) => continue,
            }
        };
        if !output.push(&format!(
            "{label}\t{}\n",
            String::from_utf8_lossy(entry.path_bytes())
        )) {
            break;
        }
    }
    Ok(())
}

fn diff(repo: &Repository, path: Option<&str>, output: &mut Output) -> anyhow::Result<()> {
    let path = path
        .map(relative_path)
        .transpose()?
        .filter(|path| path != Path::new("."));
    let mut options = DiffOptions::new();
    options
        .ignore_submodules(true)
        .update_index(false)
        .max_size(MAX_FILE_BYTES as i64);
    // Let Git prune ordinary paths. For paths with characters Git can
    // interpret as pathspec syntax, filter the deltas as literal paths below.
    if let Some(path) = &path
        && path
            .to_string_lossy()
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'/' | b'_' | b'-'))
    {
        options.disable_pathspec_match(true).pathspec(path);
    }
    let tree = match repo.head() {
        Ok(reference) => Some(reference.peel_to_tree()?),
        Err(error) if matches!(error.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => None,
        Err(error) => return Err(error.into()),
    };
    let index = repo.index()?;
    let staged = repo.diff_tree_to_index(tree.as_ref(), Some(&index), Some(&mut options))?;
    let unstaged = repo.diff_index_to_workdir(Some(&index), Some(&mut options))?;
    let matches_path = |delta: git2::DiffDelta<'_>| {
        path.as_ref().is_none_or(|path| {
            [delta.old_file().path(), delta.new_file().path()]
                .into_iter()
                .flatten()
                .any(|file| file.starts_with(path))
        })
    };
    for (label, patch) in [("Staged", staged), ("Unstaged", unstaged)] {
        if output.truncated || !patch.deltas().any(matches_path) {
            continue;
        }
        output.push(&format!("{label}\n"));
        let result = patch.print(DiffFormat::Patch, |delta, _, line| {
            if !matches_path(delta) {
                return true;
            }
            let origin = line.origin();
            let content = String::from_utf8_lossy(line.content());
            let prefix = match origin {
                '+' => "+",
                '-' => "-",
                ' ' => " ",
                _ => "",
            };
            output.push(prefix) && output.push(&content)
        });
        if !output.truncated {
            result?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn workspace_inspection_reads_files_and_git_without_changing_index() {
        let root = std::env::temp_dir().join(format!("workspace-inspection-{}", Uuid::new_v4()));
        let repo = Repository::init(&root).unwrap();
        fs::create_dir(root.join("src")).unwrap();
        fs::write(root.join("src/one.rs"), "alpha\nbeta\n").unwrap();
        fs::write(root.join("src/two.rs"), "alpha\n").unwrap();
        fs::write(root.join(".gitignore"), "ignored.rs\n").unwrap();
        fs::write(root.join("ignored.rs"), "ignored alpha\n").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("src/one.rs")).unwrap();
        index.write().unwrap();
        let index_before = fs::read(repo.path().join("index")).unwrap();
        fs::write(root.join("src/one.rs"), "alpha changed\nbeta\n").unwrap();

        let files = inspect(
            &root,
            WorkspaceInspection::Files {
                glob: Some("*.rs".into()),
                path: None,
            },
        )
        .unwrap();
        assert!(files.text.contains("one.rs"));
        assert!(files.text.contains("two.rs"));
        assert!(!files.text.contains("ignored.rs"));
        let grep = inspect(
            &root,
            WorkspaceInspection::Grep {
                pattern: "alpha.+changed".into(),
                path: Some("src".into()),
            },
        )
        .unwrap();
        assert!(grep.text.contains("one.rs:1:alpha changed"));
        assert!(!grep.text.contains("two.rs"));
        let read = inspect(
            &root,
            WorkspaceInspection::Read {
                path: "src/one.rs".into(),
                lines: Some([2, 2]),
            },
        )
        .unwrap();
        assert_eq!(read.text, "2\tbeta\n");
        assert!(!read.truncated);
        let status = inspect(&root, WorkspaceInspection::Status).unwrap();
        assert!(
            status
                .text
                .lines()
                .any(|line| line.starts_with("staged, unstaged\t") && line.ends_with("one.rs"))
        );
        assert!(
            status
                .text
                .lines()
                .any(|line| line.starts_with("untracked\t") && line.ends_with("two.rs"))
        );
        let diff = inspect(
            &root,
            WorkspaceInspection::Diff {
                path: Some("src".into()),
            },
        )
        .unwrap();
        assert!(diff.text.contains("Staged\n"));
        assert!(diff.text.contains("Unstaged\n"));
        assert!(diff.text.contains("+alpha changed\n"));
        assert!(!diff.text.contains("two.rs"));
        assert_eq!(fs::read(repo.path().join("index")).unwrap(), index_before);
        drop(index);
        drop(repo);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn workspace_inspection_bounds_paths_and_output() {
        let root = std::env::temp_dir().join(format!("workspace-paths-{}", Uuid::new_v4()));
        let checkout = root.join("checkout");
        fs::create_dir_all(&checkout).unwrap();
        fs::create_dir(checkout.join(".git")).unwrap();
        fs::write(root.join("outside.txt"), "outside the checkout").unwrap();
        fs::write(checkout.join("long.txt"), "é".repeat(MAX_OUTPUT_BYTES)).unwrap();
        let read = |path: &str| {
            inspect(
                &checkout,
                WorkspaceInspection::Read {
                    path: path.into(),
                    lines: None,
                },
            )
        };
        for path in [
            "../outside.txt",
            "..\\outside.txt",
            "/outside.txt",
            ".git/config",
        ] {
            assert!(read(path).is_err(), "{path}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("outside.txt"), checkout.join("link.txt"))
                .unwrap();
            assert!(read("link.txt").is_err());
        }
        let long = read("long.txt").unwrap();
        assert!(long.truncated);
        assert!(long.text.len() <= MAX_OUTPUT_BYTES);
        fs::remove_dir_all(root).unwrap();
    }
}
