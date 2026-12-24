//! Stable daemon-host Git ref names; constructing a ref performs no I/O.

use uuid::Uuid;

const SESSION_REF_PREFIX: &str = "refs/waku/session-";
const ARCHIVE_REF_SUFFIX: &str = "-archive";

pub fn checkpoint_ref(session_id: Uuid, turn_count: usize) -> String {
    format!("refs/waku/session-{session_id}-turn-{turn_count}")
}

pub fn turn_start_ref(session_id: Uuid, turn_count: usize) -> String {
    format!("refs/waku/session-{session_id}-turn-start-{turn_count}")
}

pub fn turn_diff_base_ref(session_id: Uuid, turn_count: usize) -> String {
    format!("refs/waku/session-{session_id}-turn-diff-{turn_count}")
}

/// Snapshot of the whole worktree taken when a session is archived, so the
/// worktree can be removed without losing work. Living under the shared
/// `refs/waku/session-<id>-` prefix means session ref deletion — including
/// the archived-session retention purge — collects it with the rest.
pub fn archive_ref(session_id: Uuid) -> String {
    format!("{SESSION_REF_PREFIX}{session_id}{ARCHIVE_REF_SUFFIX}")
}

/// Whether this ref names a session's archive snapshot.
pub fn is_archive_ref(git_ref: &str) -> bool {
    let Some(session_id) = git_ref
        .strip_prefix(SESSION_REF_PREFIX)
        .and_then(|suffix| suffix.strip_suffix(ARCHIVE_REF_SUFFIX))
    else {
        return false;
    };
    Uuid::try_parse(session_id)
        .is_ok_and(|id| id.hyphenated().encode_lower(&mut Uuid::encode_buffer()) == session_id)
}
