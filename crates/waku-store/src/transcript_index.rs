//! Normalized transcript index: flattened entries, lazy payloads, turn rows,
//! and a per-session head — the storage half of bounded transcript views.
//!
//! Entries, turns, and heads are derived from session details and messages.
//! Large tool text can live solely in payload rows. The detail document,
//! payloads, and index change in the same transaction.
//! A missing `transcript_heads` row means "not converted yet" — readers fall
//! back to a one-time legacy parse through [`StateStore::convert_transcript`],
//! which leaves the same tables it would have maintained.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;
use waku_protocol::model::{ActivityItem, AgentSession, AgentTurn, Message};
use waku_protocol::transcript::{
    FIND_MAX_MATCHES, FIND_SCAN_BYTES, MESSAGE_INLINE_BYTES, PAYLOAD_CHUNK_BYTES,
    PayloadDescriptor, PayloadWindow, TranscriptCursor, TranscriptEntry, TranscriptEntryData,
    TranscriptFindCursor, TranscriptFindMatch, TranscriptFindResult, TranscriptFindScope,
    TranscriptPayload, TranscriptPayloadField, TranscriptWindow, TranscriptWindowTarget,
};

use crate::persistence::{
    MessageColumns, fingerprint, fingerprint_bytes, message_fingerprint, message_from_row,
    to_io_error,
};

const ENTRY_KIND_MESSAGE: &str = "message";
const ENTRY_KIND_ACTIVITY: &str = "activity";

/// `transcript_payloads.field` values for the activity fields that moved out
/// of `compact`. Kept as literals: they are a storage contract, not a wire
/// enum — [`payload_field_name`] maps both ways.
fn payload_field_name(field: TranscriptPayloadField) -> &'static str {
    match field {
        TranscriptPayloadField::Output => "output",
        TranscriptPayloadField::Arguments => "arguments",
        TranscriptPayloadField::Detail => "detail",
        TranscriptPayloadField::Reasoning => "reasoning",
        TranscriptPayloadField::FileChanges => "file_changes",
        TranscriptPayloadField::ImageUrls => "image_urls",
        TranscriptPayloadField::Content => "content",
        TranscriptPayloadField::DisplayContent => "display_content",
        TranscriptPayloadField::Attachments => "attachments",
        TranscriptPayloadField::Atoms => "atoms",
        TranscriptPayloadField::Notice => "notice",
    }
}

/// Activity-only fields that live in `transcript_payloads` — message fields
/// stay in `messages` columns and are range-read from there.
const ACTIVITY_PAYLOAD_FIELDS: [TranscriptPayloadField; 6] = [
    TranscriptPayloadField::Output,
    TranscriptPayloadField::Arguments,
    TranscriptPayloadField::Detail,
    TranscriptPayloadField::Reasoning,
    TranscriptPayloadField::FileChanges,
    TranscriptPayloadField::ImageUrls,
];

/// FNV-style folding in [`message_fingerprint`]'s shape so every write path
/// hashes content the same way.
struct Fold(u64);

impl Fold {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn value(&mut self, value: u64) {
        self.0 ^= value;
        self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3).rotate_left(23);
    }

    fn text(&mut self, value: &str) {
        self.value(fingerprint(value));
    }

    fn opt_uuid(&mut self, value: Option<Uuid>) {
        match value {
            Some(id) => {
                let (high, low) = id.as_u64_pair();
                self.value(high);
                self.value(low);
            }
            None => self.value(u64::MAX),
        }
    }

    fn finish(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, PartialEq)]
enum EntryKind {
    Message,
    Activity,
}

impl EntryKind {
    fn tag(self) -> &'static str {
        match self {
            Self::Message => ENTRY_KIND_MESSAGE,
            Self::Activity => ENTRY_KIND_ACTIVITY,
        }
    }
}

struct FlatPayload<'a> {
    field: TranscriptPayloadField,
    fingerprint: u64,
    matched_cached_bytes: bool,
    bytes: u64,
    truncated: bool,
    content: Cow<'a, [u8]>,
}

pub(crate) struct FlatEntry<'a> {
    entry_id: Uuid,
    kind: EntryKind,
    turn_id: Option<Uuid>,
    after_message: u32,
    block_index: Option<u32>,
    activity_index: Option<u32>,
    fingerprint: u64,
    /// Stripped `ActivityItem` JSON for activities; `None` for messages —
    /// their columns carry everything.
    compact: Option<String>,
    payloads: Vec<FlatPayload<'a>>,
}

/// Reuses the persisted fingerprint only after an exact comparison. Retain
/// bounded tool text and leave small or exceptionally large fields uncached.
#[derive(Default)]
pub(crate) struct ActivityFingerprints {
    values: HashMap<(Uuid, TranscriptPayloadField), (Arc<[u8]>, u64)>,
    bytes: usize,
}

pub(crate) const ACTIVITY_FINGERPRINT_CACHE_BYTES: usize = 32 * 1024 * 1024;

impl ActivityFingerprints {
    pub(crate) fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub(crate) fn cached_bytes(&self) -> usize {
        self.bytes
    }

    fn fingerprint(
        &mut self,
        previous: Option<&Self>,
        id: Uuid,
        field: TranscriptPayloadField,
        content: &[u8],
    ) -> (u64, bool) {
        if content.len() < 256
            || content.len() > 1024 * 1024
            || self.bytes + content.len() > ACTIVITY_FINGERPRINT_CACHE_BYTES
        {
            return (fingerprint_bytes(content), false);
        }
        let key = (id, field);
        let matched = previous
            .and_then(|previous| previous.values.get(&key))
            .filter(|(bytes, _)| bytes.as_ref() == content);
        let value = matched
            .cloned()
            .unwrap_or_else(|| (Arc::from(content), fingerprint_bytes(content)));
        self.bytes += content.len();
        let fingerprint = value.1;
        self.values.insert(key, value);
        (fingerprint, matched.is_some())
    }
}

/// The JSON encoding one activity payload field gets in `transcript_payloads`.
/// Structured fields serialize their model value so a range read can still
/// return lossless data; text fields store the text verbatim.
fn activity_payload(
    activity: &ActivityItem,
    field: TranscriptPayloadField,
) -> Option<(Cow<'_, [u8]>, bool)> {
    match field {
        TranscriptPayloadField::Output => activity
            .output
            .as_deref()
            .map(|output| (Cow::Borrowed(output.as_bytes()), activity.output_truncated)),
        TranscriptPayloadField::Arguments => activity.arguments.as_deref().map(|arguments| {
            (
                Cow::Borrowed(arguments.as_bytes()),
                activity.output_truncated,
            )
        }),
        TranscriptPayloadField::Detail => activity
            .detail
            .as_deref()
            .map(|detail| (Cow::Borrowed(detail.as_bytes()), activity.output_truncated)),
        TranscriptPayloadField::Reasoning => activity
            .reasoning
            .as_ref()
            .and_then(|reasoning| serde_json::to_vec(reasoning).ok())
            .map(|json| (Cow::Owned(json), false)),
        TranscriptPayloadField::FileChanges => (!activity.file_changes.is_empty())
            .then(|| serde_json::to_vec(&activity.file_changes).ok())
            .flatten()
            .map(|json| (Cow::Owned(json), false)),
        TranscriptPayloadField::ImageUrls => (!activity.image_urls.is_empty())
            .then(|| serde_json::to_vec(&activity.image_urls).ok())
            .flatten()
            .map(|json| (Cow::Owned(json), false)),
        _ => None,
    }
}

/// The `ActivityItem` shape stored in `transcript_entries.compact`: every
/// bulk field stripped, every display field kept, so the row alone renders
/// the activity line.
fn compact_activity(activity: &ActivityItem) -> ActivityItem {
    // Generated images are conversation results. Keep their small, daemon-owned
    // references in the window so they can appear without opening an activity;
    // keep only small inline images in the compact row.
    let image_urls = if activity.tool_name.as_deref() == Some("image_gen") {
        activity
            .image_urls
            .iter()
            .filter(|url| {
                waku_protocol::blob::is_reference(url)
                    || (url.starts_with("data:image/") && url.len() <= 16 * 1024)
            })
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    ActivityItem {
        id: activity.id,
        source_id: activity.source_id.clone(),
        kind: activity.kind,
        title: activity.title.clone(),
        title_i18n: activity.title_i18n.clone(),
        tool_name: activity.tool_name.clone(),
        mcp_server: activity.mcp_server.clone(),
        detail: None,
        arguments: None,
        output: None,
        output_truncated: false,
        image_urls,
        failed: activity.failed,
        complete: activity.complete,
        file_changes: Vec::new(),
        display_target: activity.display_target.clone(),
        display_description: activity.display_description.clone(),
        reasoning: None,
    }
}

/// Ordering helper: flatten `session` into reading-order entries. Blocks
/// render after `after_message` persisted messages, so the interleave is
/// "activities anchored at K, then message K" — one `seq` per row, shared by
/// the writer and nothing else (reads page by `seq` directly).
pub(crate) fn flatten_transcript<'a>(
    session: &'a AgentSession,
    message_fingerprints: &[u64],
    previous: Option<&ActivityFingerprints>,
    mut activity_fingerprints: Option<&mut ActivityFingerprints>,
) -> Vec<FlatEntry<'a>> {
    let mut blocks: Vec<_> = session.transcript_blocks.iter().enumerate().collect();
    if !blocks.is_sorted_by_key(|(_, block)| block.after_message) {
        // Older snapshots can contain out-of-order blocks. Preserve the
        // original order among activities with the same anchor.
        blocks.sort_unstable_by_key(|(index, block)| (block.after_message, *index));
    }
    let mut blocks = blocks.into_iter().peekable();
    let message_count = session.messages.len();
    let mut entries = Vec::with_capacity(message_count + session.transcript_blocks.len());
    for anchor in 0..=message_count {
        while let Some((block_index, block)) =
            blocks.next_if(|(_, block)| block.after_message == anchor)
        {
            for (activity_index, activity) in block.activities.iter().enumerate() {
                let compact = compact_activity(activity);
                let compact_json = serde_json::to_string(&compact).unwrap_or_else(|_| "{}".into());
                let payloads: Vec<FlatPayload<'_>> = ACTIVITY_PAYLOAD_FIELDS
                    .iter()
                    .filter_map(|field| {
                        activity_payload(activity, *field).map(|(content, truncated)| {
                            let (fingerprint, matched_cached_bytes) =
                                match activity_fingerprints.as_deref_mut() {
                                    Some(current) => {
                                        current.fingerprint(previous, activity.id, *field, &content)
                                    }
                                    None => (fingerprint_bytes(&content), false),
                                };
                            FlatPayload {
                                field: *field,
                                fingerprint,
                                matched_cached_bytes,
                                bytes: content.len() as u64,
                                truncated,
                                content,
                            }
                        })
                    })
                    .collect();
                let mut fold = Fold::new();
                fold.value(2);
                fold.opt_uuid(activity.id.into());
                fold.opt_uuid(block.turn_id);
                fold.value(anchor as u64);
                fold.value(block_index as u64);
                fold.value(activity_index as u64);
                fold.text(&compact_json);
                for payload in &payloads {
                    fold.value(payload.fingerprint);
                }
                entries.push(FlatEntry {
                    entry_id: activity.id,
                    kind: EntryKind::Activity,
                    turn_id: block.turn_id,
                    after_message: anchor as u32,
                    block_index: Some(block_index as u32),
                    activity_index: Some(activity_index as u32),
                    fingerprint: fold.finish(),
                    compact: Some(compact_json),
                    payloads,
                });
            }
        }
        if let Some(message) = session.messages.get(anchor) {
            let mut fold = Fold::new();
            fold.value(1);
            // The save has already hashed this exact message and position.
            // Legacy index conversion builds the fingerprints here instead.
            fold.value(
                message_fingerprints
                    .get(anchor)
                    .copied()
                    .unwrap_or_else(|| message_fingerprint(message, anchor)),
            );
            entries.push(FlatEntry {
                entry_id: message.id,
                kind: EntryKind::Message,
                turn_id: message.turn_id,
                after_message: anchor as u32,
                block_index: None,
                activity_index: None,
                fingerprint: fold.finish(),
                compact: None,
                payloads: Vec::new(),
            });
        }
    }
    entries
}

struct TranscriptHead {
    revision: u64,
    entry_count: i64,
    message_count: u32,
    queued_messages: String,
    session_header: Option<String>,
    details_pruned: bool,
}

/// Cheap converted check — the head row is the index's presence marker.
pub(crate) fn has_head(connection: &Connection, session_id: &str) -> io::Result<bool> {
    connection
        .query_row(
            "SELECT 1 FROM transcript_heads WHERE session_id = ?1",
            params![session_id],
            |_| Ok(()),
        )
        .optional()
        .map(|row| row.is_some())
        .map_err(to_io_error)
}

fn read_head(connection: &Connection, session_id: &str) -> io::Result<Option<TranscriptHead>> {
    connection
        .prepare_cached(
            "SELECT revision, entry_count, message_count, queued_messages, details_pruned, session_header
             FROM transcript_heads WHERE session_id = ?1",
        )
        .map_err(to_io_error)?
        .query_row(params![session_id], |row| {
            Ok(TranscriptHead {
                revision: row.get::<_, i64>(0)? as u64,
                entry_count: row.get(1)?,
                message_count: row.get::<_, i64>(2)? as u32,
                queued_messages: row.get(3)?,
                session_header: row.get(5)?,
                details_pruned: row.get::<_, i64>(4)? != 0,
            })
        })
        .optional()
        .map_err(to_io_error)
}

pub(crate) struct StoredTranscriptIndex {
    entries: Vec<(Uuid, u64)>,
    payloads: HashMap<(Uuid, String), (u64, bool)>,
    turns: HashMap<Uuid, (i64, String)>,
}

pub(crate) enum ToolTextComparison {
    Fingerprint,
    Bytes { cached_bytes_are_current: bool },
}

impl StoredTranscriptIndex {
    pub(crate) fn cache_size(&self) -> usize {
        self.entries.capacity() * size_of::<(Uuid, u64)>()
            + self.payloads.capacity() * (size_of::<(Uuid, String, u64, bool)>() + 16)
            + self.turns.capacity() * size_of::<(Uuid, i64, String)>()
            + self
                .turns
                .values()
                .map(|(_, data)| data.capacity())
                .sum::<usize>()
    }
}

fn stored_transcript_index(
    connection: &Connection,
    session_id: &str,
) -> io::Result<StoredTranscriptIndex> {
    let stored_entries: Vec<(Uuid, u64)> = {
        let mut statement = connection
            .prepare_cached(
                "SELECT entry_id, fingerprint FROM transcript_entries
                 WHERE session_id = ?1 ORDER BY seq",
            )
            .map_err(to_io_error)?;
        statement
            .query_map(params![session_id], |row| {
                Ok((
                    Uuid::parse_str(&row.get::<_, String>(0)?).unwrap_or_default(),
                    row.get::<_, i64>(1)? as u64,
                ))
            })
            .map_err(to_io_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(to_io_error)?
    };
    let stored_payloads: HashMap<(Uuid, String), (u64, bool)> = {
        let mut statement = connection
            .prepare_cached(
                "SELECT entry_id, field, fingerprint, truncated FROM transcript_payloads
                 WHERE session_id = ?1",
            )
            .map_err(to_io_error)?;
        statement
            .query_map(params![session_id], |row| {
                Ok((
                    (
                        Uuid::parse_str(&row.get::<_, String>(0)?).unwrap_or_default(),
                        row.get::<_, String>(1)?,
                    ),
                    (row.get::<_, i64>(2)? as u64, row.get::<_, bool>(3)?),
                ))
            })
            .map_err(to_io_error)?
            .collect::<Result<HashMap<_, _>, _>>()
            .map_err(to_io_error)?
    };
    let stored_turns: HashMap<Uuid, (i64, String)> = {
        let mut statement = connection
            .prepare_cached(
                "SELECT turn_id, position, data FROM transcript_turns WHERE session_id = ?1",
            )
            .map_err(to_io_error)?;
        statement
            .query_map(params![session_id], |row| {
                Ok((
                    Uuid::parse_str(&row.get::<_, String>(0)?).unwrap_or_default(),
                    (row.get::<_, i64>(1)?, row.get::<_, String>(2)?),
                ))
            })
            .map_err(to_io_error)?
            .collect::<Result<HashMap<_, _>, _>>()
            .map_err(to_io_error)?
    };

    Ok(StoredTranscriptIndex {
        entries: stored_entries,
        payloads: stored_payloads,
        turns: stored_turns,
    })
}

/// Rebuild `session`'s normalized index inside `transaction`. Returns the
/// row identities and fingerprints for reuse after commit.
///
/// The diff keeps appends cheap: a row whose `(entry_id, fingerprint)` still
/// matches its `seq` is not rewritten, and payload rows likewise. Rewinds and
/// splices land as deletes/upserts at their shifted positions, which is what
/// makes `(seq, entry_id)` cursors self-invalidating.
pub(crate) fn write_transcript_index(
    transaction: &Connection,
    session: &AgentSession,
    flat: &[FlatEntry<'_>],
    cached: Option<&StoredTranscriptIndex>,
    tool_text_comparison: ToolTextComparison,
) -> io::Result<StoredTranscriptIndex> {
    let session_id = session.id.to_string();
    let head = read_head(transaction, &session_id)?;
    let next_revision = head.as_ref().map_or(1, |head| head.revision + 1);

    let loaded;
    let stored = match cached {
        Some(cached) => cached,
        None => {
            loaded = stored_transcript_index(transaction, &session_id)?;
            &loaded
        }
    };
    let mut current = StoredTranscriptIndex {
        entries: Vec::with_capacity(flat.len()),
        payloads: HashMap::with_capacity(stored.payloads.len()),
        turns: HashMap::with_capacity(session.turns.len()),
    };

    let mut changed = false;

    // Entries: upsert rows whose identity or content moved, then drop the
    // tail beyond the new length — rewinds truncate there.
    for (seq, entry) in flat.iter().enumerate() {
        let fingerprint = (entry.entry_id, entry.fingerprint);
        current.entries.push(fingerprint);
        if stored.entries.get(seq) == Some(&fingerprint) {
            continue;
        }
        changed = true;
        transaction
            .execute(
                "INSERT INTO transcript_entries
                   (session_id, seq, entry_id, kind, turn_id, after_message,
                    block_index, activity_index, revision, fingerprint, compact, compact_bytes)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT(session_id, seq) DO UPDATE SET
                   entry_id = excluded.entry_id,
                   kind = excluded.kind,
                   turn_id = excluded.turn_id,
                   after_message = excluded.after_message,
                   block_index = excluded.block_index,
                   activity_index = excluded.activity_index,
                   revision = excluded.revision,
                   fingerprint = excluded.fingerprint,
                   compact = excluded.compact,
                   compact_bytes = excluded.compact_bytes",
                params![
                    session_id,
                    seq as i64,
                    entry.entry_id.to_string(),
                    entry.kind.tag(),
                    entry.turn_id.map(|id| id.to_string()),
                    entry.after_message as i64,
                    entry.block_index.map(|index| index as i64),
                    entry.activity_index.map(|index| index as i64),
                    next_revision as i64,
                    entry.fingerprint as i64,
                    entry.compact,
                    entry.compact.as_ref().map_or(0, |compact| compact.len()) as i64,
                ],
            )
            .map_err(to_io_error)?;
    }
    if stored.entries.len() > flat.len() {
        changed = true;
        transaction
            .execute(
                "DELETE FROM transcript_entries
                 WHERE session_id = ?1 AND seq >= ?2",
                params![session_id, flat.len() as i64],
            )
            .map_err(to_io_error)?;
    }

    // A stored field absent from the current projection must be removed.
    for entry in flat {
        if entry.payloads.is_empty() {
            continue;
        }
        for payload in &entry.payloads {
            let field = payload_field_name(payload.field).to_owned();
            let key = (entry.entry_id, field);
            let identity = (payload.fingerprint, payload.truncated);
            let same_fingerprint = stored.payloads.get(&key) == Some(&identity);
            current.payloads.insert(key, identity);
            // Tool text detached from the detail document is authoritative.
            // A matching hash is useful for the projection, but only a
            // byte comparison may suppress this canonical write.
            let needs_byte_comparison = if let ToolTextComparison::Bytes {
                cached_bytes_are_current,
            } = tool_text_comparison
            {
                matches!(
                    payload.field,
                    TranscriptPayloadField::Detail
                        | TranscriptPayloadField::Arguments
                        | TranscriptPayloadField::Output
                ) && !(cached_bytes_are_current && payload.matched_cached_bytes)
            } else {
                false
            };
            if same_fingerprint && !needs_byte_comparison {
                continue;
            }
            let updated = transaction
                .prepare_cached(
                    "INSERT INTO transcript_payloads
                       (session_id, entry_id, field, revision, fingerprint, bytes, truncated, content)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                     ON CONFLICT(session_id, entry_id, field) DO UPDATE SET
                       revision = excluded.revision,
                       fingerprint = excluded.fingerprint,
                       bytes = excluded.bytes,
                       truncated = excluded.truncated,
                       content = excluded.content
                     WHERE transcript_payloads.fingerprint <> excluded.fingerprint
                        OR transcript_payloads.truncated <> excluded.truncated
                        OR transcript_payloads.content IS NOT excluded.content",
                )
                .map_err(to_io_error)?
                .execute(params![
                    session_id,
                    entry.entry_id.to_string(),
                    payload_field_name(payload.field),
                    next_revision as i64,
                    payload.fingerprint as i64,
                    payload.bytes as i64,
                    payload.truncated,
                    payload.content.as_ref(),
                ])
                .map_err(to_io_error)?;
            changed |= updated > 0;
        }
    }
    for key @ (entry_id, field) in stored.payloads.keys() {
        if current.payloads.contains_key(key) {
            continue;
        }
        changed = true;
        transaction
            .execute(
                "DELETE FROM transcript_payloads
                 WHERE session_id = ?1 AND entry_id = ?2 AND field = ?3",
                params![session_id, entry_id.to_string(), field],
            )
            .map_err(to_io_error)?;
    }

    // Turns: one row per AgentTurn, keyed by id.
    for (position, turn) in session.turns.iter().enumerate() {
        let position = position as i64;
        let data = serde_json::to_string(turn).map_err(to_io_error)?;
        let turn_row = (position, data);
        if stored.turns.get(&turn.id) != Some(&turn_row) {
            changed = true;
            transaction
                .execute(
                    "INSERT INTO transcript_turns
                           (session_id, turn_id, turn_count, position, data)
                         VALUES (?1, ?2, ?3, ?4, ?5)
                         ON CONFLICT(session_id, turn_id) DO UPDATE SET
                           turn_count = excluded.turn_count,
                           position = excluded.position,
                           data = excluded.data",
                    params![
                        session_id,
                        turn.id.to_string(),
                        turn.turn_count as i64,
                        position,
                        turn_row.1
                    ],
                )
                .map_err(to_io_error)?;
        }
        current.turns.insert(turn.id, turn_row);
    }
    for turn_id in stored.turns.keys() {
        if current.turns.contains_key(turn_id) {
            continue;
        }
        changed = true;
        transaction
            .execute(
                "DELETE FROM transcript_turns WHERE session_id = ?1 AND turn_id = ?2",
                params![session_id, turn_id.to_string()],
            )
            .map_err(to_io_error)?;
    }

    let queued_messages = serde_json::to_string(&session.queued_messages).map_err(to_io_error)?;
    let session_header = crate::persistence::transcript_session_header(session)?;
    if !changed
        && let Some(head) = head
        && head.entry_count == flat.len() as i64
        && head.message_count as usize == session.messages.len()
        && head.queued_messages == queued_messages
        && head.session_header.as_deref() == Some(&session_header)
        && head.details_pruned == session.details_pruned
    {
        return Ok(current);
    }
    transaction
        .execute(
            "INSERT INTO transcript_heads
                   (session_id, revision, entry_count, message_count, queued_messages, details_pruned,
                    session_header)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(session_id) DO UPDATE SET
                   revision = excluded.revision,
                   entry_count = excluded.entry_count,
                   message_count = excluded.message_count,
                   queued_messages = excluded.queued_messages,
                   details_pruned = excluded.details_pruned,
                   session_header = excluded.session_header",
            params![
                session_id,
                next_revision as i64,
                flat.len() as i64,
                session.messages.len() as i64,
                queued_messages,
                i64::from(session.details_pruned),
                session_header,
            ],
        )
        .map_err(to_io_error)?;
    Ok(current)
}

/// Drop every normalized row for a removed session — shares the delete path
/// with `sessions`/`session_details`/`messages`.
pub(crate) fn delete_transcript_index(
    transaction: &Connection,
    session_id: &str,
) -> io::Result<()> {
    for table in [
        "transcript_entries",
        "transcript_payloads",
        "transcript_turns",
        "transcript_heads",
    ] {
        transaction
            .execute(
                &format!("DELETE FROM {table} WHERE session_id = ?1"),
                params![session_id],
            )
            .map_err(to_io_error)?;
    }
    Ok(())
}

/// Detail pruning keeps activity skeletons but drops their bulk fields —
/// mirror that by clearing payload rows and stamping the head, so a window
/// read reports the fields `available: false` instead of resurrecting them.
pub(crate) fn prune_transcript_index(transaction: &Connection, session_id: &str) -> io::Result<()> {
    let Some(head) = read_head(transaction, session_id)? else {
        return Ok(());
    };
    if head.details_pruned {
        return Ok(());
    }
    transaction
        .execute(
            "DELETE FROM transcript_payloads WHERE session_id = ?1",
            params![session_id],
        )
        .map_err(to_io_error)?;
    transaction
        .execute(
            "UPDATE transcript_heads
             SET details_pruned = 1, revision = ?2 WHERE session_id = ?1",
            params![session_id, (head.revision + 1) as i64],
        )
        .map_err(to_io_error)?;
    Ok(())
}

struct EntryRow {
    seq: i64,
    entry_id: Uuid,
    kind: EntryKind,
    turn_id: Option<Uuid>,
    after_message: u32,
    block_index: Option<u32>,
    activity_index: Option<u32>,
    revision: u64,
    compact: Option<String>,
}

fn read_entry_range(
    connection: &Connection,
    session_id: &str,
    seq_lo: i64,
    seq_hi: i64,
) -> io::Result<Vec<EntryRow>> {
    let mut statement = connection
        .prepare_cached(
            "SELECT seq, entry_id, kind, turn_id, after_message, block_index,
                    activity_index, revision, compact
             FROM transcript_entries
             WHERE session_id = ?1 AND seq >= ?2 AND seq < ?3
             ORDER BY seq",
        )
        .map_err(to_io_error)?;
    let rows = statement
        .query_map(params![session_id, seq_lo, seq_hi], |row| {
            Ok(EntryRow {
                seq: row.get(0)?,
                entry_id: Uuid::parse_str(&row.get::<_, String>(1)?).unwrap_or_default(),
                kind: if row.get::<_, String>(2)? == ENTRY_KIND_MESSAGE {
                    EntryKind::Message
                } else {
                    EntryKind::Activity
                },
                turn_id: row
                    .get::<_, Option<String>>(3)?
                    .and_then(|id| Uuid::parse_str(&id).ok()),
                after_message: row.get::<_, i64>(4)? as u32,
                block_index: row.get::<_, Option<i64>>(5)?.map(|index| index as u32),
                activity_index: row.get::<_, Option<i64>>(6)?.map(|index| index as u32),
                revision: row.get::<_, i64>(7)? as u64,
                compact: row.get(8)?,
            })
        })
        .map_err(to_io_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(to_io_error)?;
    Ok(rows)
}

fn entry_at_seq(
    connection: &Connection,
    session_id: &str,
    seq: i64,
) -> io::Result<Option<(i64, Uuid)>> {
    connection
        .query_row(
            "SELECT seq, entry_id FROM transcript_entries
             WHERE session_id = ?1 AND seq = ?2",
            params![session_id, seq],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    Uuid::parse_str(&row.get::<_, String>(1)?).unwrap_or_default(),
                ))
            },
        )
        .optional()
        .map_err(to_io_error)
}

/// The messages-table row shape `message_from_row` parses, with byte-clipped
/// `content`/`display_content` and their true totals fetched alongside.
struct MessageRow {
    message: Message,
    content_bytes: u64,
    content_clipped: bool,
    display_content_bytes: Option<u64>,
    display_content_clipped: bool,
}

fn read_window_messages(
    connection: &Connection,
    session_id: &str,
    positions: &[u32],
) -> io::Result<HashMap<u32, MessageRow>> {
    if positions.is_empty() {
        return Ok(HashMap::new());
    }
    let inline_cap = (MESSAGE_INLINE_BYTES + 8) as i64;
    // Positions are window-local message anchors — bounded by the page size.
    let placeholders = positions.iter().map(|_| "?").collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT position, id, turn_id, role,
                CAST(substr(CAST(content AS BLOB), 1, {inline_cap}) AS BLOB),
                octet_length(content),
                CAST(substr(CAST(COALESCE(display_content, '') AS BLOB), 1, {inline_cap}) AS BLOB),
                CASE WHEN display_content IS NULL THEN NULL ELSE octet_length(display_content) END,
                attachments, atoms, created_at, streaming, sent_by_task, hidden,
                notice, context_mark, report_trigger, reference_context
         FROM messages
         WHERE session_id = ?1 AND position IN ({placeholders})"
    );
    let mut params_vec: Vec<rusqlite::types::Value> = Vec::with_capacity(positions.len() + 1);
    params_vec.push(rusqlite::types::Value::Text(session_id.to_owned()));
    for position in positions {
        params_vec.push(rusqlite::types::Value::Integer(*position as i64));
    }
    let mut statement = connection.prepare(&sql).map_err(to_io_error)?;
    let rows = statement
        .query_map(rusqlite::params_from_iter(params_vec), |row| {
            let position = row.get::<_, i64>(0)? as u32;
            let content_blob = row.get::<_, Vec<u8>>(4)?;
            let content_bytes = row.get::<_, i64>(5)? as u64;
            // `substr` of a zero-byte blob is NULL — an absent/empty
            // display_content reads the same way.
            let display_blob = row.get::<_, Option<Vec<u8>>>(6)?.unwrap_or_default();
            let display_bytes = row.get::<_, Option<i64>>(7)?.map(|bytes| bytes as u64);
            let columns: MessageColumns = (
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                String::from_utf8_lossy(&clip_utf8(&content_blob, MESSAGE_INLINE_BYTES))
                    .into_owned(),
                if display_bytes.is_some() {
                    Some(
                        String::from_utf8_lossy(&clip_utf8(&display_blob, MESSAGE_INLINE_BYTES))
                            .into_owned(),
                    )
                } else {
                    None
                },
                row.get(8)?,
                row.get(9)?,
                row.get(10)?,
                row.get(11)?,
                row.get(12)?,
                row.get(13)?,
                row.get(14)?,
                row.get(15)?,
                row.get(16)?,
                row.get(17)?,
            );
            Ok((position, columns, content_bytes, display_bytes))
        })
        .map_err(to_io_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(to_io_error)?;
    let mut messages = HashMap::with_capacity(rows.len());
    for (position, columns, content_bytes, display_bytes) in rows {
        let Some(mut message) = message_from_row(columns) else {
            continue;
        };
        let content_clipped = (message.content.len() as u64) < content_bytes;
        let display_clipped = display_bytes.is_some_and(|bytes| {
            (message.display_content.as_ref().map_or(0, |d| d.len()) as u64) < bytes
        });
        // A row whose content is a mid-clip loses the boundary code point —
        // drop the lossy tail so the visible text never renders a
        // replacement char the range read would contradict.
        if content_clipped && message.content.ends_with('\u{FFFD}') {
            message.content.pop();
        }
        if display_clipped
            && let Some(display) = &mut message.display_content
            && display.ends_with('\u{FFFD}')
        {
            display.pop();
        }
        messages.insert(
            position,
            MessageRow {
                message,
                content_bytes,
                content_clipped,
                display_content_bytes: display_bytes,
                display_content_clipped: display_clipped,
            },
        );
    }
    Ok(messages)
}

/// Truncate a fetched BLOB prefix at the last full code point — the byte
/// budget is on UTF-8 bytes, never mid-sequence.
fn clip_utf8<'a>(bytes: &'a [u8], cap: usize) -> &'a [u8] {
    if bytes.len() <= cap {
        return bytes;
    }
    let mut end = cap;
    while end > 0 && (bytes[end] & 0b1100_0000) == 0b1000_0000 {
        end -= 1;
    }
    &bytes[..end]
}

fn read_entry_payloads(
    connection: &Connection,
    session_id: &str,
    entry_ids: &[Uuid],
) -> io::Result<HashMap<Uuid, Vec<PayloadDescriptor>>> {
    if entry_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let placeholders = entry_ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT entry_id, field, revision, bytes, truncated
         FROM transcript_payloads
         WHERE session_id = ?1 AND entry_id IN ({placeholders})"
    );
    let mut params_vec: Vec<rusqlite::types::Value> = Vec::with_capacity(entry_ids.len() + 1);
    params_vec.push(rusqlite::types::Value::Text(session_id.to_owned()));
    for entry_id in entry_ids {
        params_vec.push(rusqlite::types::Value::Text(entry_id.to_string()));
    }
    let mut statement = connection.prepare(&sql).map_err(to_io_error)?;
    let rows = statement
        .query_map(rusqlite::params_from_iter(params_vec), |row| {
            Ok((
                Uuid::parse_str(&row.get::<_, String>(0)?).unwrap_or_default(),
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)? as u64,
                row.get::<_, i64>(3)? as u64,
                row.get::<_, i64>(4)? != 0,
            ))
        })
        .map_err(to_io_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(to_io_error)?;
    let mut payloads: HashMap<Uuid, Vec<PayloadDescriptor>> = HashMap::new();
    for (entry_id, field, revision, bytes, truncated) in rows {
        let Some(field) = ACTIVITY_PAYLOAD_FIELDS
            .iter()
            .find(|known| payload_field_name(**known) == field)
            .copied()
        else {
            continue;
        };
        payloads
            .entry(entry_id)
            .or_default()
            .push(PayloadDescriptor {
                field,
                revision,
                bytes,
                truncated,
                available: true,
            });
    }
    // Fields present in the activity but already pruned have no row — the
    // descriptor still lists them as unavailable placeholders.
    Ok(payloads)
}

// Count using Go's JSON escaping, which is at least as large as serde's and
// keeps both implementations' decisions aligned for HTML-sensitive text.
fn entry_json_bytes(entry: &TranscriptEntry) -> io::Result<usize> {
    let json = serde_json::to_vec(entry).map_err(to_io_error)?;
    let mut size = json.len();
    for &byte in &json {
        if matches!(byte, b'<' | b'>' | b'&') {
            size = size.saturating_add(5);
        }
    }
    for sequence in json.windows(3) {
        if matches!(sequence, [0xe2, 0x80, 0xa8 | 0xa9]) {
            size = size.saturating_add(3);
        }
    }
    Ok(size)
}

fn set_anchor_text(entry: &mut TranscriptEntry, display: bool, text: &str, total: u64) {
    if let TranscriptEntryData::Message {
        message,
        content_window,
        ..
    } = &mut entry.data
    {
        if display {
            message.display_content = Some(text.to_owned());
        } else {
            message.content = text.to_owned();
            *content_window = ((text.len() as u64) < total).then_some(PayloadWindow {
                offset: 0,
                len: text.len() as u64,
                total,
            });
        }
    }
}

fn fit_anchor_text(
    entry: &mut TranscriptEntry,
    display: bool,
    text: &str,
    total: u64,
    budget: usize,
) -> io::Result<()> {
    set_anchor_text(entry, display, text, total);
    if entry_json_bytes(entry)?.saturating_add(2) <= budget {
        return Ok(());
    }
    set_anchor_text(entry, display, "", total);
    let (mut lo, mut hi) = (0, text.len());
    while lo < hi {
        let mid = lo + (hi - lo + 1) / 2;
        let mut end = mid;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        set_anchor_text(entry, display, &text[..end], total);
        if entry_json_bytes(entry)?.saturating_add(2) <= budget {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    while !text.is_char_boundary(lo) {
        lo -= 1;
    }
    set_anchor_text(entry, display, &text[..lo], total);
    Ok(())
}

fn fit_window_anchor(entry: &mut TranscriptEntry, budget: usize) -> io::Result<()> {
    if entry_json_bytes(entry)?.saturating_add(2) <= budget {
        return Ok(());
    }
    let TranscriptEntryData::Message {
        message, payloads, ..
    } = &entry.data
    else {
        return Err(io::Error::other(
            "transcript anchor metadata exceeds the byte budget",
        ));
    };
    let content = message.content.clone();
    let display = message.display_content.clone();
    let total = payloads
        .iter()
        .find(|payload| payload.field == TranscriptPayloadField::Content)
        .filter(|payload| payload.available)
        .map(|payload| payload.bytes)
        .filter(|total| *total >= content.len() as u64)
        .ok_or_else(|| io::Error::other("invalid transcript anchor descriptor"))?;
    if let Some(display) = &display
        && !payloads.iter().any(|payload| {
            payload.field == TranscriptPayloadField::DisplayContent
                && payload.available
                && payload.bytes >= display.len() as u64
        })
    {
        return Err(io::Error::other("invalid transcript anchor descriptor"));
    }
    set_anchor_text(entry, false, "", total);
    if display.is_some() {
        set_anchor_text(entry, true, "", total);
    }
    if entry_json_bytes(entry)?.saturating_add(2) > budget {
        return Err(io::Error::other(
            "transcript anchor metadata exceeds the byte budget",
        ));
    }
    if let Some(display) = display {
        fit_anchor_text(entry, true, &display, total, budget)?;
    }
    fit_anchor_text(entry, false, &content, total, budget)
}

fn read_window_session_header(
    connection: &Connection,
    session_id: &str,
    head: &TranscriptHead,
) -> io::Result<Option<Box<AgentSession>>> {
    let Some(data) = &head.session_header else {
        return Ok(None);
    };
    let Some(mut session) = crate::persistence::read_session_skeleton(connection, session_id)?
    else {
        return Ok(None);
    };
    let mut stored: AgentSession = serde_json::from_str(data).map_err(to_io_error)?;
    if stored.history_generation != session.history_generation {
        return Ok(None);
    }
    stored.migrate_legacy_state();
    stored.details_pruned = head.details_pruned;
    crate::persistence::apply_session_detail(&mut session, stored);
    Ok(Some(Box::new(session)))
}

/// One bounded read of the flattened index. `None` means the session has no
/// head row — the caller converts it (one-time legacy parse) and retries.
pub(crate) fn read_transcript_window(
    connection: &Connection,
    session_id: Uuid,
    target: &TranscriptWindowTarget,
    max_entries: u32,
    max_bytes: u32,
    known_revision: Option<u64>,
    defer_navigation: bool,
) -> io::Result<Option<TranscriptWindow>> {
    let sid = session_id.to_string();
    let Some(head) = read_head(connection, &sid)? else {
        return Ok(None);
    };
    let mut queued_messages: Vec<waku_protocol::model::QueuedMessage> =
        serde_json::from_str(&head.queued_messages).unwrap_or_default();
    if !queued_messages.is_empty() {
        let mut delivered = connection
            .prepare_cached("SELECT 1 FROM messages WHERE id = ?1 AND session_id = ?2")
            .map_err(to_io_error)?;
        let mut pending = Vec::with_capacity(queued_messages.len());
        for queued in queued_messages {
            if !delivered
                .exists(params![queued.id.to_string(), sid])
                .map_err(to_io_error)?
            {
                pending.push(queued);
            }
        }
        queued_messages = pending;
    }
    let session_header = if matches!(
        target,
        TranscriptWindowTarget::Latest | TranscriptWindowTarget::Around { .. }
    ) {
        read_window_session_header(connection, &sid, &head)?
    } else {
        None
    };
    let event_cursor = session_header
        .as_ref()
        .and_then(|header| header.runtime_event_cursor);
    let mut window = TranscriptWindow {
        session_id,
        revision: head.revision,
        unchanged: false,
        invalid_cursor: false,
        entries: Vec::new(),
        previous: None,
        next: None,
        has_more_before: false,
        has_more_after: false,
        message_base: 0,
        message_count: head.message_count,
        entry_count: head.entry_count,
        converted: true,
        legacy_read: false,
        turns: Vec::new(),
        navigation: None,
        queued_messages,
        session_header,
        event_cursor,
    };
    if known_revision == Some(head.revision) {
        window.unchanged = true;
        return Ok(Some(window));
    }

    if matches!(target, TranscriptWindowTarget::Navigation) {
        window.navigation = Some(read_transcript_navigation(connection, &sid)?);
        return Ok(Some(window));
    }

    let limit = max_entries.max(1).min(2000) as i64;
    let (mut seq_lo, mut seq_hi, invalid): (i64, i64, bool) = match target {
        TranscriptWindowTarget::Navigation => unreachable!("navigation returned above"),
        TranscriptWindowTarget::Latest => {
            // The latest user turn anchors the window's top; a turn bigger
            // than the budget yields its tail rather than its head — the
            // last entries are the live/most recent content.
            let start: Option<i64> = connection
                .prepare_cached(
                    "SELECT seq FROM transcript_entries
                     WHERE session_id = ?1
                       AND turn_id = (
                         SELECT turn_id FROM transcript_turns
                         WHERE session_id = ?1 ORDER BY position DESC LIMIT 1
                       )
                     ORDER BY seq LIMIT 1",
                )
                .map_err(to_io_error)?
                .query_row(params![sid], |row| row.get(0))
                .optional()
                .map_err(to_io_error)?;
            let lo = start.unwrap_or(0).max(head.entry_count - limit);
            (lo, head.entry_count, false)
        }
        TranscriptWindowTarget::Before { cursor } => {
            match entry_at_seq(connection, &sid, cursor.seq)? {
                Some((_, id)) if id == cursor.entry_id => {
                    ((cursor.seq - limit).max(0), cursor.seq, false)
                }
                _ => (0, 0, true),
            }
        }
        TranscriptWindowTarget::After { cursor } => {
            match entry_at_seq(connection, &sid, cursor.seq)? {
                Some((_, id)) if id == cursor.entry_id => (
                    cursor.seq + 1,
                    (cursor.seq + 1 + limit).min(head.entry_count),
                    false,
                ),
                _ => (0, 0, true),
            }
        }
        TranscriptWindowTarget::Around { entry_id } => {
            let seq: Option<i64> = connection
                .query_row(
                    "SELECT seq FROM transcript_entries
                     WHERE session_id = ?1 AND entry_id = ?2",
                    params![sid, entry_id.to_string()],
                    |row| row.get(0),
                )
                .optional()
                .map_err(to_io_error)?;
            match seq {
                Some(seq) => {
                    let half = limit / 2;
                    (
                        (seq - half).max(0),
                        seq.saturating_add(half.max(1)).min(head.entry_count),
                        false,
                    )
                }
                None => (0, 0, true),
            }
        }
        TranscriptWindowTarget::Turn { turn_id, after } => {
            let lo: Option<i64> = if let Some(after) = after {
                Some(*after + 1)
            } else {
                connection
                    .query_row(
                        "SELECT min(seq) FROM transcript_entries
                         WHERE session_id = ?1 AND turn_id = ?2",
                        params![sid, turn_id.to_string()],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(to_io_error)?
                    .flatten()
            };
            match lo {
                Some(lo) => (lo, (lo + limit).min(head.entry_count), false),
                // An unknown turn is a client-side structural miss, like an
                // invalid cursor.
                None => (0, 0, true),
            }
        }
    };
    if invalid {
        window.invalid_cursor = true;
        return Ok(Some(window));
    }

    // A turn-scoped read filters by turn_id; everything else is a
    // contiguous seq range.
    let rows = if let TranscriptWindowTarget::Turn { turn_id, .. } = target {
        let mut statement = connection
            .prepare(
                "SELECT seq, entry_id, kind, turn_id, after_message, block_index,
                        activity_index, revision, compact
                 FROM transcript_entries
                 WHERE session_id = ?1 AND turn_id = ?2 AND seq >= ?3
                 ORDER BY seq LIMIT ?4",
            )
            .map_err(to_io_error)?;
        statement
            .query_map(
                params![sid, turn_id.to_string(), seq_lo, seq_hi - seq_lo],
                |row| {
                    Ok(EntryRow {
                        seq: row.get(0)?,
                        entry_id: Uuid::parse_str(&row.get::<_, String>(1)?).unwrap_or_default(),
                        kind: if row.get::<_, String>(2)? == ENTRY_KIND_MESSAGE {
                            EntryKind::Message
                        } else {
                            EntryKind::Activity
                        },
                        turn_id: row
                            .get::<_, Option<String>>(3)?
                            .and_then(|id| Uuid::parse_str(&id).ok()),
                        after_message: row.get::<_, i64>(4)? as u32,
                        block_index: row.get::<_, Option<i64>>(5)?.map(|index| index as u32),
                        activity_index: row.get::<_, Option<i64>>(6)?.map(|index| index as u32),
                        revision: row.get::<_, i64>(7)? as u64,
                        compact: row.get(8)?,
                    })
                },
            )
            .map_err(to_io_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(to_io_error)?
    } else {
        read_entry_range(connection, &sid, seq_lo, seq_hi)?
    };

    // The byte budget trims from the far edge of the requested direction:
    // `before`/`latest`/`around` keep the tail, `after`/`turn` keep the head.
    let byte_limit = max_bytes.max(4096) as usize;
    let trim_front = matches!(
        target,
        TranscriptWindowTarget::Latest
            | TranscriptWindowTarget::Before { .. }
            | TranscriptWindowTarget::Around { .. }
    );
    let assembled = assemble_entries(connection, &sid, &rows)?;
    let mut sized: Vec<(usize, TranscriptEntry)> = assembled
        .into_iter()
        .map(|entry| Ok((entry_json_bytes(&entry)?.saturating_add(1), entry)))
        .collect::<io::Result<_>>()?;
    let mut total: usize = sized.iter().map(|(bytes, _)| *bytes).sum::<usize>() + 1;
    while total > byte_limit && !sized.is_empty() {
        let (bytes, _) = if trim_front {
            sized.remove(0)
        } else {
            sized.pop().expect("sized nonempty")
        };
        total -= bytes;
    }
    if let TranscriptWindowTarget::Around { entry_id } = target {
        // The anchor must survive trimming: restore a front-trimmed window
        // ending at it before losing the reveal target entirely.
        if sized.iter().all(|(_, entry)| entry.entry_id() != *entry_id) {
            let anchor = rows.iter().position(|row| row.entry_id == *entry_id);
            if let Some(index) = anchor {
                let mut reassembled = assemble_entries(connection, &sid, &rows[index..=index])?;
                if let Some(entry) = reassembled.first_mut() {
                    fit_window_anchor(entry, byte_limit)?;
                }
                sized = reassembled
                    .into_iter()
                    .map(|entry| Ok((entry_json_bytes(&entry)?.saturating_add(1), entry)))
                    .collect::<io::Result<_>>()?;
            }
        }
    }
    if !matches!(target, TranscriptWindowTarget::Around { .. })
        && sized.is_empty()
        && !rows.is_empty()
    {
        // Retain the entry nearest the requested edge, with descriptors for
        // text omitted from this page, so pagination can make progress.
        let index = if trim_front { rows.len() - 1 } else { 0 };
        let mut reassembled = assemble_entries(connection, &sid, &rows[index..=index])?;
        if let Some(entry) = reassembled.first_mut() {
            fit_window_anchor(entry, byte_limit)?;
        }
        sized = reassembled
            .into_iter()
            .map(|entry| Ok((entry_json_bytes(&entry)?.saturating_add(1), entry)))
            .collect::<io::Result<_>>()?;
    }
    let entries: Vec<TranscriptEntry> = sized.into_iter().map(|(_, entry)| entry).collect();
    if !entries.is_empty() {
        seq_lo = entries.first().expect("entries nonempty").seq;
        seq_hi = entries.last().expect("entries nonempty").seq + 1;
        window.has_more_before = seq_lo > 0;
        window.has_more_after = seq_hi < head.entry_count;
        // Before/After exclude their cursor entry. Anchor continuations to
        // the actual loaded edges, after byte trimming, so no entry is skipped.
        window.previous = window.has_more_before.then_some(TranscriptCursor {
            seq: seq_lo,
            entry_id: entries.first().expect("entries nonempty").entry_id(),
        });
        window.next = window.has_more_after.then_some(TranscriptCursor {
            seq: seq_hi - 1,
            entry_id: entries.last().expect("entries nonempty").entry_id(),
        });
        window.message_base = entries
            .iter()
            .find(|entry| matches!(entry.data, TranscriptEntryData::Message { .. }))
            .map(|entry| entry.after_message)
            .unwrap_or_else(|| entries.first().expect("entries nonempty").after_message);
    }
    window.entries = entries;

    // Turn metadata for the covered ids plus the latest turn — row builders
    // read status/timing without the detail blob.
    let mut turn_ids: HashSet<String> = window
        .entries
        .iter()
        .filter_map(|entry| entry.turn_id.map(|id| id.to_string()))
        .collect();
    let latest_turn: Option<String> = connection
        .query_row(
            "SELECT turn_id FROM transcript_turns
             WHERE session_id = ?1 ORDER BY position DESC LIMIT 1",
            params![sid],
            |row| row.get(0),
        )
        .optional()
        .map_err(to_io_error)?;
    turn_ids.extend(latest_turn);
    if !turn_ids.is_empty() {
        let placeholders = turn_ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
        let sql = format!(
            "SELECT data FROM transcript_turns
             WHERE session_id = ?1 AND turn_id IN ({placeholders})"
        );
        let mut params_vec: Vec<rusqlite::types::Value> = Vec::with_capacity(turn_ids.len() + 1);
        params_vec.push(rusqlite::types::Value::Text(sid.clone()));
        for turn_id in &turn_ids {
            params_vec.push(rusqlite::types::Value::Text(turn_id.clone()));
        }
        let mut statement = connection.prepare(&sql).map_err(to_io_error)?;
        window.turns = statement
            .query_map(rusqlite::params_from_iter(params_vec), |row| {
                row.get::<_, String>(0)
            })
            .map_err(to_io_error)?
            .filter_map(|row| row.ok())
            .filter_map(|data| serde_json::from_str::<AgentTurn>(&data).ok())
            .collect();
    }
    if !defer_navigation
        && matches!(
            target,
            TranscriptWindowTarget::Latest | TranscriptWindowTarget::Around { .. }
        )
    {
        window.navigation = Some(read_transcript_navigation(connection, &sid)?);
    }
    Ok(Some(window))
}

fn read_transcript_navigation(
    connection: &Connection,
    session_id: &str,
) -> io::Result<Vec<waku_protocol::transcript::TranscriptNavigationEntry>> {
    let mut statement = connection
        .prepare_cached(
            "SELECT id, position, substr(COALESCE(display_content, content), 1, 400)
         FROM messages WHERE session_id = ?1 AND role = 'user' AND hidden = 0
         ORDER BY position",
        )
        .map_err(to_io_error)?;
    let rows = statement
        .query_map(params![session_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, u32>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(to_io_error)?;
    let mut navigation = Vec::new();
    for row in rows {
        let (id, message_index, prompt) = row.map_err(to_io_error)?;
        let message_id = Uuid::parse_str(&id)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        navigation.push(waku_protocol::transcript::TranscriptNavigationEntry {
            message_id,
            message_index,
            prompt,
        });
    }
    Ok(navigation)
}

/// Hydrate `rows` into wire entries: message rows join `messages` (bodies
/// byte-clipped with continuation descriptors), activity rows parse their
/// `compact` JSON and describe their payload rows.
fn assemble_entries(
    connection: &Connection,
    session_id: &str,
    rows: &[EntryRow],
) -> io::Result<Vec<TranscriptEntry>> {
    let positions: Vec<u32> = rows
        .iter()
        .filter(|row| row.kind == EntryKind::Message)
        .map(|row| row.after_message)
        .collect();
    let messages = read_window_messages(connection, session_id, &positions)?;
    let activity_ids: Vec<Uuid> = rows
        .iter()
        .filter(|row| row.kind == EntryKind::Activity)
        .map(|row| row.entry_id)
        .collect();
    let payloads = read_entry_payloads(connection, session_id, &activity_ids)?;

    let mut entries = Vec::with_capacity(rows.len());
    for row in rows {
        let data = match row.kind {
            EntryKind::Message => {
                let Some(stored) = messages.get(&row.after_message) else {
                    // A message row gone mid-conversion: skip the entry —
                    // the next revision converges it.
                    continue;
                };
                let mut descriptors = vec![PayloadDescriptor {
                    field: TranscriptPayloadField::Content,
                    revision: row.revision,
                    bytes: stored.content_bytes,
                    truncated: false,
                    available: true,
                }];
                if let Some(bytes) = stored.display_content_bytes {
                    descriptors.push(PayloadDescriptor {
                        field: TranscriptPayloadField::DisplayContent,
                        revision: row.revision,
                        bytes,
                        truncated: false,
                        available: true,
                    });
                }
                if stored.display_content_clipped || stored.content_clipped {
                    // Continuation descriptors already cover the ranges.
                }
                let content_window = stored.content_clipped.then(|| PayloadWindow {
                    offset: 0,
                    len: stored.message.content.len() as u64,
                    total: stored.content_bytes,
                });
                TranscriptEntryData::Message {
                    message: Box::new(stored.message.clone()),
                    content_window,
                    payloads: descriptors,
                }
            }
            EntryKind::Activity => {
                let activity: ActivityItem =
                    serde_json::from_str(row.compact.as_deref().unwrap_or("{}"))
                        .map_err(to_io_error)?;
                TranscriptEntryData::Activity {
                    activity: Box::new(activity),
                    payloads: payloads.get(&row.entry_id).cloned().unwrap_or_default(),
                }
            }
        };
        entries.push(TranscriptEntry {
            seq: row.seq,
            revision: row.revision,
            turn_id: row.turn_id,
            after_message: row.after_message,
            block_index: row.block_index,
            activity_index: row.activity_index,
            data,
        });
    }
    Ok(entries)
}

/// Range-read one stored field. `None` when the session is unconverted — the
/// caller converts and retries; `unavailable` reports pruned fields.
pub(crate) fn read_transcript_payload(
    connection: &Connection,
    session_id: Uuid,
    entry_id: Uuid,
    field: TranscriptPayloadField,
    expected_revision: Option<u64>,
    offset: u64,
    limit: u64,
) -> io::Result<Option<TranscriptPayload>> {
    let sid = session_id.to_string();
    if read_head(connection, &sid)?.is_none() {
        return Ok(None);
    }
    let entry = connection
        .query_row(
            "SELECT kind, revision FROM transcript_entries
             WHERE session_id = ?1 AND entry_id = ?2",
            params![sid, entry_id.to_string()],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as u64)),
        )
        .optional()
        .map_err(to_io_error)?;
    let Some((kind, entry_revision)) = entry else {
        return Ok(Some(TranscriptPayload {
            entry_id,
            field,
            revision: 0,
            stale: false,
            total_bytes: 0,
            offset,
            content: String::new(),
            complete: true,
            unavailable: Some("entry no longer exists".into()),
        }));
    };
    let limit = limit.clamp(1, PAYLOAD_CHUNK_BYTES) as i64;
    // Message fields read their `messages` columns; activity fields read
    // `transcript_payloads` rows.
    let (content, total_bytes, _truncated, revision, content_offset) = if kind == ENTRY_KIND_MESSAGE
    {
        let column = match field {
            TranscriptPayloadField::Content => "content",
            TranscriptPayloadField::DisplayContent => "display_content",
            TranscriptPayloadField::Attachments => "attachments",
            TranscriptPayloadField::Atoms => "atoms",
            TranscriptPayloadField::Notice => "notice",
            _ => {
                return Ok(Some(TranscriptPayload {
                    entry_id,
                    field,
                    revision: entry_revision,
                    stale: false,
                    total_bytes: 0,
                    offset,
                    content: String::new(),
                    complete: true,
                    unavailable: Some("field does not exist on messages".into()),
                }));
            }
        };
        // Fetch `limit` plus a code-point pad on each side so the returned
        // string is whole UTF-8 regardless of where `offset` landed.
        let row: Option<(Vec<u8>, Option<i64>)> = connection
            .query_row(
                &format!(
                    "SELECT CAST(substr(CAST({column} AS BLOB), ?2, ?3) AS BLOB),
                            octet_length({column})
                     FROM messages WHERE session_id = ?1 AND id = ?4"
                ),
                params![
                    sid,
                    offset.saturating_sub(4).max(0) as i64 + 1,
                    limit + 8,
                    entry_id.to_string()
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(to_io_error)?;
        match row {
            Some((blob, Some(total))) => {
                let (text, true_offset) = utf8_range(&blob, offset, limit as u64);
                (text, total as u64, false, entry_revision, true_offset)
            }
            Some((blob, None)) => (
                String::from_utf8_lossy(&blob).into_owned(),
                0,
                false,
                entry_revision,
                offset,
            ),
            _ => {
                return Ok(Some(TranscriptPayload {
                    entry_id,
                    field,
                    revision: entry_revision,
                    stale: false,
                    total_bytes: 0,
                    offset,
                    content: String::new(),
                    complete: true,
                    unavailable: Some("field is absent".into()),
                }));
            }
        }
    } else {
        let row: Option<(Vec<u8>, i64, i64, i64)> = connection
            .query_row(
                "SELECT CAST(substr(content, ?2, ?3) AS BLOB), bytes, truncated, revision
                 FROM transcript_payloads
                 WHERE session_id = ?1 AND entry_id = ?4 AND field = ?5",
                params![
                    sid,
                    offset.saturating_sub(4).max(0) as i64 + 1,
                    limit + 8,
                    entry_id.to_string(),
                    payload_field_name(field),
                ],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()
            .map_err(to_io_error)?;
        match row {
            Some((blob, total, truncated, revision)) => {
                let (text, true_offset) = utf8_range(&blob, offset, limit as u64);
                (
                    text,
                    total as u64,
                    truncated != 0,
                    revision as u64,
                    true_offset,
                )
            }
            None => {
                return Ok(Some(TranscriptPayload {
                    entry_id,
                    field,
                    revision: entry_revision,
                    stale: false,
                    total_bytes: 0,
                    offset,
                    content: String::new(),
                    complete: true,
                    unavailable: Some("payload was pruned".into()),
                }));
            }
        }
    };
    let stale = expected_revision.is_some_and(|expected| expected != revision);
    let byte_len = content.len() as u64;
    Ok(Some(TranscriptPayload {
        entry_id,
        field,
        revision,
        stale,
        total_bytes,
        offset: content_offset,
        content,
        complete: content_offset + byte_len >= total_bytes,
        unavailable: None,
    }))
}

/// Extract the whole-UTF-8 string for `[offset, offset+limit)` out of a BLOB
/// fetched with a code-point pad on both ends. Returns the text plus the
/// byte offset it actually starts at — the pad shrinks to the boundary,
/// never shifts it, so reassembly by `offset` stays exact.
fn utf8_range(blob: &[u8], offset: u64, limit: u64) -> (String, u64) {
    // The fetched window starts `pad` bytes before `offset` so a mid-code-
    // point `offset` can still be honored exactly.
    let pad = offset.saturating_sub(4).max(0);
    let want_lo = ((offset - pad) as usize).min(blob.len());
    let want_hi = ((offset + limit - pad) as usize).min(blob.len());
    let mut lo = want_lo;
    while lo < want_hi && (blob[lo] & 0b1100_0000) == 0b1000_0000 {
        lo += 1;
    }
    let mut hi = want_hi;
    // `hi` is an exclusive bound — when it already sits at the buffer end
    // it is on a boundary by construction.
    while hi > lo && hi < blob.len() && (blob[hi] & 0b1100_0000) == 0b1000_0000 {
        hi -= 1;
    }
    (
        String::from_utf8_lossy(&blob[lo.min(hi)..hi]).into_owned(),
        pad + lo as u64,
    )
}

/// One bounded, resumable literal scan over the whole retained transcript —
/// conversation bodies and lazy tool fields alike.
pub(crate) fn find_transcript(
    connection: &Connection,
    session_id: Uuid,
    request: &waku_protocol::transcript::TranscriptFindRequest,
) -> io::Result<TranscriptFindResult> {
    let sid = session_id.to_string();
    let Some(head) = read_head(connection, &sid)? else {
        // Unconverted: report incomplete coverage rather than zero matches.
        return Ok(TranscriptFindResult {
            session_id,
            revision: 0,
            matches: Vec::new(),
            count: 0,
            complete: false,
            cursor: None,
            index_complete: false,
        });
    };
    let scopes: HashSet<TranscriptFindScope> = if request.scopes.is_empty() {
        [
            TranscriptFindScope::Conversation,
            TranscriptFindScope::Outputs,
        ]
        .into_iter()
        .collect()
    } else {
        request.scopes.iter().copied().collect()
    };
    let needle = request.query.to_ascii_lowercase();
    let after_seq = request.after.map(|after| after.seq).unwrap_or(-1);
    let mut matches = Vec::new();
    let mut examined: u64 = 0;
    let resume = request.cursor;
    let mut end: Option<TranscriptFindCursor> = None;
    let mut complete = false;
    // The resume cursor's `seq` is the next entry to examine — a mid-entry
    // stop points at its own entry, a finished one at its successor.
    let mut page_lo = resume.map(|cursor| cursor.seq).unwrap_or(0).max(0);
    const FIND_PAGE: i64 = 512;
    'scan: loop {
        let page_hi = page_lo.saturating_add(FIND_PAGE).min(head.entry_count);
        let rows = read_entry_range(connection, &sid, page_lo, page_hi)?;
        let Some(last_seq) = rows.last().map(|last| last.seq) else {
            complete = true;
            break;
        };
        let hits = find_field_hits(connection, &sid, page_lo, page_hi, &needle, &scopes)?;
        for row in rows {
            // Within one entry the in-scope fields scan in a fixed order so
            // a mid-entry cursor resumes deterministically.
            let fields: Vec<TranscriptPayloadField> = if row.kind == EntryKind::Message {
                if scopes.contains(&TranscriptFindScope::Conversation) {
                    vec![TranscriptPayloadField::Content]
                } else {
                    Vec::new()
                }
            } else {
                let mut fields = Vec::new();
                if scopes.contains(&TranscriptFindScope::Outputs) {
                    fields.push(TranscriptPayloadField::Output);
                }
                if scopes.contains(&TranscriptFindScope::Arguments) {
                    fields.push(TranscriptPayloadField::Arguments);
                }
                if scopes.contains(&TranscriptFindScope::Reasoning) {
                    fields.push(TranscriptPayloadField::Reasoning);
                }
                if scopes.contains(&TranscriptFindScope::Details) {
                    fields.push(TranscriptPayloadField::Detail);
                }
                fields
            };
            for field in fields {
                // A mid-entry resume skips fields already scanned — field
                // order is the enum's declaration order.
                let resuming = resume.is_some_and(|resume| resume.seq == row.seq);
                if resuming
                    && resume.is_some_and(|resume| resume.field.is_some_and(|at| field < at))
                {
                    continue;
                }
                if !hits.contains(&(row.seq, field)) {
                    continue;
                }
                let mut field_offset =
                    if resuming && resume.is_some_and(|resume| resume.field == Some(field)) {
                        resume.expect("checked above").field_offset
                    } else {
                        0
                    };
                // Chunked fetch bounds a megabyte tool output per call.
                loop {
                    let chunk = read_field_chunk(
                        connection,
                        &sid,
                        &row,
                        field,
                        field_offset,
                        FIND_SCAN_BYTES.min(PAYLOAD_CHUNK_BYTES),
                    )?;
                    let Some((text, total)) = chunk else {
                        break;
                    };
                    examined = examined.saturating_add(text.len() as u64);
                    let folded = text.to_ascii_lowercase();
                    for (index, _) in folded.match_indices(&needle) {
                        if row.seq >= after_seq {
                            let snippet = snippet_at(&text, index, needle.len());
                            matches.push(TranscriptFindMatch {
                                entry_id: row.entry_id,
                                seq: row.seq,
                                field,
                                offset: field_offset + index as u64,
                                len: needle.len() as u64,
                                snippet: snippet.0,
                                match_offset_in_snippet: snippet.1,
                                revision: head.revision,
                            });
                        }
                    }
                    field_offset += text.len() as u64;
                    if matches.len() >= FIND_MAX_MATCHES as usize || examined >= FIND_SCAN_BYTES {
                        end = Some(TranscriptFindCursor {
                            seq: row.seq,
                            field: Some(field),
                            field_offset,
                        });
                        break 'scan;
                    }
                    if field_offset >= total {
                        break;
                    }
                }
            }
            end = Some(TranscriptFindCursor {
                seq: row.seq + 1,
                field: None,
                field_offset: 0,
            });
        }
        if last_seq + 1 >= head.entry_count {
            complete = true;
            break;
        }
        page_lo = last_seq + 1;
    }
    let result_cursor = if complete { None } else { end };
    Ok(TranscriptFindResult {
        session_id,
        revision: head.revision,
        count: matches.len() as u64,
        matches,
        complete,
        cursor: result_cursor,
        index_complete: true,
    })
}

/// Find matches for a whole page without copying non-matching text out of
/// SQLite. The literal predicates retain the original ASCII folding.
fn find_field_hits(
    connection: &Connection,
    session_id: &str,
    lo: i64,
    hi: i64,
    needle: &str,
    scopes: &HashSet<TranscriptFindScope>,
) -> io::Result<HashSet<(i64, TranscriptPayloadField)>> {
    let activity_field = |scope, field| scopes.contains(&scope).then(|| payload_field_name(field));
    let mut statement = connection
        .prepare_cached(
            "SELECT e.seq, 'content'
               FROM transcript_entries e
               JOIN messages m ON m.id = e.entry_id AND m.session_id = e.session_id
              WHERE ?5 AND e.session_id = ?1 AND e.seq >= ?2 AND e.seq < ?3
                AND e.kind = 'message' AND instr(lower(m.content), ?4) > 0
              UNION ALL
             SELECT e.seq, p.field
               FROM transcript_entries e
               JOIN transcript_payloads p
                 ON p.session_id = e.session_id AND p.entry_id = e.entry_id
              WHERE e.session_id = ?1 AND e.seq >= ?2 AND e.seq < ?3
                AND e.kind = 'activity' AND p.field IN (?6, ?7, ?8, ?9)
                AND instr(lower(CAST(p.content AS TEXT)), ?4) > 0",
        )
        .map_err(to_io_error)?;
    let rows = statement
        .query_map(
            params![
                session_id,
                lo,
                hi,
                needle,
                scopes.contains(&TranscriptFindScope::Conversation),
                activity_field(TranscriptFindScope::Outputs, TranscriptPayloadField::Output),
                activity_field(
                    TranscriptFindScope::Arguments,
                    TranscriptPayloadField::Arguments
                ),
                activity_field(
                    TranscriptFindScope::Reasoning,
                    TranscriptPayloadField::Reasoning
                ),
                activity_field(TranscriptFindScope::Details, TranscriptPayloadField::Detail),
            ],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )
        .map_err(to_io_error)?;
    let mut hits = HashSet::new();
    for row in rows {
        let (seq, field) = row.map_err(to_io_error)?;
        if let Some(field) = std::iter::once(TranscriptPayloadField::Content)
            .chain(ACTIVITY_PAYLOAD_FIELDS)
            .find(|candidate| payload_field_name(*candidate) == field)
        {
            hits.insert((seq, field));
        }
    }
    Ok(hits)
}

/// Fetch `[offset, offset+len)` of one searchable field — message columns or
/// payload rows, same shape as the range read.
fn read_field_chunk(
    connection: &Connection,
    session_id: &str,
    row: &EntryRow,
    field: TranscriptPayloadField,
    offset: u64,
    limit: u64,
) -> io::Result<Option<(String, u64)>> {
    let limit = limit.clamp(1, PAYLOAD_CHUNK_BYTES) as i64;
    if row.kind == EntryKind::Message {
        let row: Option<(Vec<u8>, i64)> = connection
            .query_row(
                "SELECT CAST(substr(CAST(content AS BLOB), ?2, ?3) AS BLOB),
                        octet_length(content)
                 FROM messages WHERE session_id = ?1 AND id = ?4",
                params![
                    session_id,
                    offset as i64 + 1,
                    limit,
                    row.entry_id.to_string()
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(to_io_error)?;
        Ok(row.map(|(blob, total)| {
            (
                String::from_utf8_lossy(&clip_utf8(&blob, limit as usize)).into_owned(),
                total as u64,
            )
        }))
    } else {
        let row: Option<(Vec<u8>, i64)> = connection
            .query_row(
                "SELECT CAST(substr(content, ?2, ?3) AS BLOB), bytes
                 FROM transcript_payloads
                 WHERE session_id = ?1 AND entry_id = ?4 AND field = ?5",
                params![
                    session_id,
                    offset as i64 + 1,
                    limit,
                    row.entry_id.to_string(),
                    payload_field_name(field)
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(to_io_error)?;
        Ok(row.map(|(blob, total)| {
            (
                String::from_utf8_lossy(&clip_utf8(&blob, limit as usize)).into_owned(),
                total as u64,
            )
        }))
    }
}

/// Context around a match: up to ~120 bytes centered on it, clipped to
/// code-point boundaries.
fn snippet_at(text: &str, match_offset: usize, match_len: usize) -> (String, u64) {
    const CONTEXT: usize = 60;
    let mut start = match_offset.saturating_sub(CONTEXT);
    while start > 0 && !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (match_offset + match_len + CONTEXT).min(text.len());
    while end < text.len() && !text.is_char_boundary(end) {
        end += 1;
    }
    (text[start..end].to_owned(), (match_offset - start) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ActivityKind, MessageRole, ProviderKind, TranscriptBlock, TurnStatus};
    use crate::persistence::{PersistedState, StateStore};
    use std::path::PathBuf;
    use waku_protocol::transcript::TranscriptFindRequest;

    fn temporary_directory() -> PathBuf {
        std::env::temp_dir().join(format!("waku-transcript-index-{}", Uuid::new_v4()))
    }

    fn store_in(directory: &std::path::Path) -> StateStore {
        StateStore::daemon(directory.join("app.db"))
    }

    #[test]
    fn transcript_read_flush_updates_only_the_requested_task() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::empty();
        let first = session_with_transcript();
        let second = session_with_transcript();
        let (first_id, second_id) = (first.id, second.id);
        state.push_session(first);
        state.push_session(second);
        store.save(&mut state).unwrap();
        let old_revision = store.transcript_revision(first_id).unwrap().unwrap();

        state
            .session_mut(first_id)
            .unwrap()
            .queued_messages
            .push(waku_protocol::model::QueuedMessage::new("queued for first"));
        state
            .session_mut(second_id)
            .unwrap()
            .push_message(MessageRole::Assistant, "second task still dirty");
        let batch = store.transcript_read_batch(&mut state, first_id).unwrap();
        assert_eq!(batch.dirty_ids, HashSet::from([first_id]));
        state.unmark_sessions_dirty(&batch.dirty_ids);
        store.write_batch(&batch).unwrap();

        let window = store
            .read_transcript_window(
                first_id,
                &TranscriptWindowTarget::Latest,
                4,
                u32::MAX,
                Some(old_revision),
            )
            .unwrap()
            .unwrap();
        assert!(window.revision > old_revision);
        assert_eq!(window.queued_messages[0].content, "queued for first");
        assert!(state.is_session_dirty(second_id));
        let second = store.load_session_detail(second_id).unwrap().unwrap();
        assert_eq!(second.messages.last().unwrap().content, "answer 2");
        std::fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn a_save_repairs_index_rows_removed_by_another_connection() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::empty();
        let session = session_with_transcript();
        let id = session.id;
        let activity_id = session.transcript_blocks[0].activities[0].id;
        state.push_session(session);
        store.save(&mut state).unwrap();

        let other = Connection::open(store.path()).unwrap();
        other
            .execute(
                "DELETE FROM transcript_payloads WHERE session_id = ?1 AND entry_id = ?2",
                params![id.to_string(), activity_id.to_string()],
            )
            .unwrap();
        state.mark_session_dirty(id);
        store.save(&mut state).unwrap();
        let payload = store
            .read_transcript_payload(
                id,
                activity_id,
                TranscriptPayloadField::Output,
                None,
                0,
                128,
            )
            .unwrap()
            .unwrap();
        assert_eq!(payload.content, "output text number 0 with needle 0");
        std::fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn a_same_length_tool_output_edit_replaces_cached_payload_bytes() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::empty();
        let mut session = session_with_transcript();
        let id = session.id;
        let activity = &mut session.transcript_blocks[0].activities[0];
        let activity_id = activity.id;
        activity.output = Some("old ".repeat(128));
        state.push_session(session);
        store.save(&mut state).unwrap();
        let before = store
            .read_transcript_payload(
                id,
                activity_id,
                TranscriptPayloadField::Output,
                None,
                0,
                512,
            )
            .unwrap()
            .unwrap();

        let replacement = "new ".repeat(128);
        state.session_mut(id).unwrap().transcript_blocks[0].activities[0].output =
            Some(replacement.clone());
        store.save(&mut state).unwrap();
        let after = store
            .read_transcript_payload(
                id,
                activity_id,
                TranscriptPayloadField::Output,
                None,
                0,
                512,
            )
            .unwrap()
            .unwrap();
        assert!(after.revision > before.revision);
        assert_eq!(after.content, replacement);
        std::fs::remove_dir_all(directory).ok();
    }

    fn activity(kind: ActivityKind, title: &str, output: Option<&str>) -> ActivityItem {
        let mut item = ActivityItem::new(
            Some(format!("tool-{title}")),
            kind,
            title.to_owned(),
            Some("{\"args\":1}".into()),
            true,
        );
        item.output = output.map(|output| output.to_owned());
        item
    }

    /// Three turns: each one user message, one assistant reply, and one
    /// tool-activity block anchored after the user message.
    fn session_with_transcript() -> AgentSession {
        let mut session = AgentSession::new(Uuid::nil(), ProviderKind::Codex);
        for index in 0..3 {
            let turn_id = session.begin_turn(format!("question {index}"));
            session.transcript_blocks.push(TranscriptBlock {
                after_message: index * 2 + 1,
                turn_id: Some(turn_id),
                activities: vec![activity(
                    ActivityKind::Command,
                    &format!("run-{index}"),
                    Some(&format!("output text number {index} with needle {index}")),
                )],
            });
            session.messages.push(crate::model::Message::new_for_turn(
                MessageRole::Assistant,
                format!("answer {index}"),
                turn_id,
            ));
            session.finish_active_turn(TurnStatus::Completed);
        }
        session
    }

    #[test]
    fn transcript_entries_keep_activity_order_at_shared_anchors() {
        let mut session = session_with_transcript();
        let mut extra = session.transcript_blocks[0].clone();
        extra.activities[0].id = Uuid::new_v4();
        let mut expected: Vec<_> = session
            .transcript_blocks
            .iter()
            .map(|block| block.activities[0].id)
            .collect();
        expected.insert(1, extra.activities[0].id);
        session.transcript_blocks.reverse();
        session.transcript_blocks.push(extra);

        let activities: Vec<_> = flatten_transcript(&session, &[], None, None)
            .iter()
            .filter(|entry| entry.kind == EntryKind::Activity)
            .map(|entry| entry.entry_id)
            .collect();
        assert_eq!(activities, expected);
    }

    #[test]
    fn latest_page_reads_saved_settings_after_a_catalog_only_edit() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::empty();
        let mut session = session_with_transcript();
        session.runtime_mode = waku_protocol::model::RuntimeMode::FullAccess;
        session.model = Some("saved-model".into());
        let session_id = session.id;
        state.push_session(session);
        store.save(&mut state).unwrap();

        let latest = |revision| {
            store
                .read_transcript_window(
                    session_id,
                    &TranscriptWindowTarget::Latest,
                    2,
                    64 * 1024,
                    revision,
                )
                .unwrap()
                .unwrap()
        };
        let first = latest(None);
        assert_eq!(first.entries.len(), 2);
        assert!(first.has_more_before);
        let header = first.session_header.unwrap();
        assert_eq!(
            header.runtime_mode,
            waku_protocol::model::RuntimeMode::FullAccess
        );
        assert_eq!(header.model.as_deref(), Some("saved-model"));
        assert!(header.messages.is_empty());
        assert!(header.transcript_blocks.is_empty());
        assert!(header.turns.is_empty());

        let session = state.session_mut(session_id).unwrap();
        session.release_transcript();
        session.runtime_mode = waku_protocol::model::RuntimeMode::AutoAcceptEdits;
        session.model = Some("new-model".into());
        state.mark_session_dirty(session_id);
        store.save(&mut state).unwrap();

        let next = latest(Some(first.revision));
        assert!(next.unchanged);
        assert!(next.entries.is_empty());
        let header = next.session_header.unwrap();
        assert_eq!(
            header.runtime_mode,
            waku_protocol::model::RuntimeMode::AutoAcceptEdits
        );
        assert_eq!(header.model.as_deref(), Some("new-model"));
        assert_eq!(
            store
                .load_session_detail(session_id)
                .unwrap()
                .unwrap()
                .messages
                .len(),
            6
        );
        std::fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn latest_window_pages_back_through_older_entries() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let session = session_with_transcript();
        let session_id = session.id;
        state.push_session(session);
        store.save(&mut state).unwrap();

        let revision = store.transcript_revision(session_id).unwrap();
        assert!(revision.is_some(), "save must write the index head");

        // 3 turns x (user + 1 activity + assistant) = 9 flattened entries.
        let latest = store
            .read_transcript_window(
                session_id,
                &TranscriptWindowTarget::Latest,
                4,
                u32::MAX,
                None,
            )
            .unwrap()
            .expect("indexed session");
        assert!(!latest.invalid_cursor);
        assert!(latest.has_more_before);
        assert!(!latest.has_more_after);
        assert_eq!(latest.entry_count, 9);
        assert!(latest.entries.len() <= 4);
        assert!(
            latest.entries.iter().all(|entry| entry.seq >= 5),
            "the tail window holds the last entries"
        );

        // Page back before the window's first entry.
        let before = store
            .read_transcript_window(
                session_id,
                &TranscriptWindowTarget::Before {
                    cursor: latest.previous.expect("older entries remain"),
                },
                4,
                u32::MAX,
                None,
            )
            .unwrap()
            .expect("indexed session");
        assert!(!before.invalid_cursor);
        assert!(
            before
                .entries
                .iter()
                .all(|entry| entry.seq < latest.entries[0].seq)
        );

        // An entry id that never sat at that seq must not silently splice.
        let stale = store
            .read_transcript_window(
                session_id,
                &TranscriptWindowTarget::Before {
                    cursor: TranscriptCursor {
                        seq: 0,
                        entry_id: latest.entries[0].entry_id(),
                    },
                },
                4,
                u32::MAX,
                None,
            )
            .unwrap()
            .expect("indexed session");
        assert!(stale.invalid_cursor);

        // Unchanged short-circuit.
        let unchanged = store
            .read_transcript_window(
                session_id,
                &TranscriptWindowTarget::Latest,
                4,
                u32::MAX,
                revision,
            )
            .unwrap()
            .expect("indexed session");
        assert!(unchanged.unchanged);
        std::fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn continuation_cursors_visit_every_entry_once_in_both_directions() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let mut session = session_with_transcript();
        // Force byte-limited pages to split earlier than the entry ceiling,
        // while every individual message still fits in the smallest budget.
        for message in &mut session.messages {
            message.content = "response text ".repeat(150);
        }
        let id = session.id;
        let expected: Vec<_> = (0..3)
            .flat_map(|turn| {
                [
                    session.messages[turn * 2].id,
                    session.transcript_blocks[turn].activities[0].id,
                    session.messages[turn * 2 + 1].id,
                ]
            })
            .collect();
        state.push_session(session);
        store.save(&mut state).unwrap();
        for max_entries in [2, 4] {
            for max_bytes in [4096, u32::MAX] {
                let mut page = store
                    .read_transcript_window(
                        id,
                        &TranscriptWindowTarget::Latest,
                        max_entries,
                        max_bytes,
                        None,
                    )
                    .unwrap()
                    .unwrap();
                if max_entries == 4 && max_bytes == 4096 {
                    assert!(
                        page.entries.len() < 3,
                        "fixture must exercise byte trimming"
                    );
                }
                let mut reverse: Vec<_> = page
                    .entries
                    .iter()
                    .rev()
                    .map(TranscriptEntry::entry_id)
                    .collect();
                let mut reads = 0;
                while page.has_more_before {
                    reads += 1;
                    assert!(reads <= expected.len(), "backward paging must terminate");
                    page = store
                        .read_transcript_window(
                            id,
                            &TranscriptWindowTarget::Before {
                                cursor: page.previous.expect("older entries need a continuation"),
                            },
                            max_entries,
                            max_bytes,
                            None,
                        )
                        .unwrap()
                        .unwrap();
                    assert!(
                        !page.entries.is_empty(),
                        "a continuation must make progress"
                    );
                    reverse.extend(page.entries.iter().rev().map(TranscriptEntry::entry_id));
                }
                assert!(page.previous.is_none());
                reverse.reverse();
                assert_eq!(
                    reverse, expected,
                    "backward paging skipped or repeated an entry"
                );
                let mut forward: Vec<_> =
                    page.entries.iter().map(TranscriptEntry::entry_id).collect();
                reads = 0;
                while page.has_more_after {
                    reads += 1;
                    assert!(reads <= expected.len(), "forward paging must terminate");
                    page = store
                        .read_transcript_window(
                            id,
                            &TranscriptWindowTarget::After {
                                cursor: page.next.expect("newer entries need a continuation"),
                            },
                            max_entries,
                            max_bytes,
                            None,
                        )
                        .unwrap()
                        .unwrap();
                    assert!(
                        !page.entries.is_empty(),
                        "a continuation must make progress"
                    );
                    forward.extend(page.entries.iter().map(TranscriptEntry::entry_id));
                }
                assert!(page.next.is_none());
                assert_eq!(
                    forward, expected,
                    "forward paging skipped or repeated an entry"
                );
            }
        }
        std::fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn oversized_message_remains_reachable_from_every_page_direction() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::empty();
        let mut session = session_with_transcript();
        let content = "🙂\\\"".repeat(12_000);
        session.messages[2].content = content.clone();
        let id = session.id;
        let entry_id = session.messages[2].id;
        let expected: Vec<_> = (0..3)
            .flat_map(|turn| {
                [
                    session.messages[turn * 2].id,
                    session.transcript_blocks[turn].activities[0].id,
                    session.messages[turn * 2 + 1].id,
                ]
            })
            .collect();
        let targets = [
            TranscriptWindowTarget::Before {
                cursor: TranscriptCursor {
                    seq: 4,
                    entry_id: session.transcript_blocks[1].activities[0].id,
                },
            },
            TranscriptWindowTarget::After {
                cursor: TranscriptCursor {
                    seq: 2,
                    entry_id: session.messages[1].id,
                },
            },
            TranscriptWindowTarget::Turn {
                turn_id: session.messages[2].turn_id.unwrap(),
                after: None,
            },
        ];
        state.push_session(session);
        store.save(&mut state).unwrap();
        for target in targets {
            let page = store
                .read_transcript_window_with_options(id, &target, 1, 4096, None, true)
                .unwrap()
                .unwrap();
            assert!(!page.invalid_cursor);
            assert_eq!(page.entries.len(), 1, "page lost its oversized entry");
            let entry = &page.entries[0];
            assert_eq!(entry.entry_id(), entry_id);
            assert!(serde_json::to_vec(entry).unwrap().len() + 2 <= 4096);
            let TranscriptEntryData::Message { message, .. } = &entry.data else {
                panic!("expected message");
            };
            assert!(content.starts_with(&message.content));
            let mut recovered = message.content.clone();
            for _ in 0..4 {
                if recovered.len() == content.len() {
                    break;
                }
                let rest = store
                    .read_transcript_payload(
                        id,
                        entry_id,
                        TranscriptPayloadField::Content,
                        Some(entry.revision),
                        recovered.len() as u64,
                        65536,
                    )
                    .unwrap()
                    .unwrap();
                assert!(!rest.stale && rest.unavailable.is_none());
                assert_eq!(rest.offset, recovered.len() as u64);
                assert!(!rest.content.is_empty());
                recovered.push_str(&rest.content);
            }
            assert_eq!(recovered, content);
            assert_eq!(page.previous.unwrap().entry_id, entry_id);
            assert_eq!(page.next.unwrap().entry_id, entry_id);
        }
        let mut page = store
            .read_transcript_window(id, &TranscriptWindowTarget::Latest, 2, 4096, None)
            .unwrap()
            .unwrap();
        let mut reverse = Vec::new();
        for _ in 0..=expected.len() {
            assert!(
                !page.invalid_cursor && !page.entries.is_empty(),
                "backward paging must make progress"
            );
            reverse.extend(page.entries.iter().rev().map(TranscriptEntry::entry_id));
            if !page.has_more_before {
                break;
            }
            page = store
                .read_transcript_window(
                    id,
                    &TranscriptWindowTarget::Before {
                        cursor: page.previous.unwrap(),
                    },
                    2,
                    4096,
                    None,
                )
                .unwrap()
                .unwrap();
        }
        assert!(!page.has_more_before);
        reverse.reverse();
        assert_eq!(reverse, expected);
        let mut forward = Vec::new();
        for _ in 0..=expected.len() {
            assert!(
                !page.invalid_cursor && !page.entries.is_empty(),
                "forward paging must make progress"
            );
            forward.extend(page.entries.iter().map(TranscriptEntry::entry_id));
            if !page.has_more_after {
                break;
            }
            page = store
                .read_transcript_window(
                    id,
                    &TranscriptWindowTarget::After {
                        cursor: page.next.unwrap(),
                    },
                    2,
                    4096,
                    None,
                )
                .unwrap()
                .unwrap();
        }
        assert!(!page.has_more_after);
        assert_eq!(forward, expected);
        std::fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn oversized_activity_metadata_returns_explicit_error() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::empty();
        let mut session = session_with_transcript();
        session.transcript_blocks[0].activities[0].title = "large metadata ".repeat(400);
        let id = session.id;
        let cursor = TranscriptCursor {
            seq: 2,
            entry_id: session.messages[1].id,
        };
        state.push_session(session);
        store.save(&mut state).unwrap();
        let error = store
            .read_transcript_window_with_options(
                id,
                &TranscriptWindowTarget::Before { cursor },
                1,
                4096,
                None,
                true,
            )
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("metadata exceeds the byte budget")
        );
        std::fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn navigation_indexes_all_visible_prompts_and_reveals_an_unloaded_turn() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let mut session = session_with_transcript();
        session.messages[0].content = "large prompt ".repeat(10_000);
        session.begin_hidden_turn("Internal continuation");
        session.finish_active_turn(TurnStatus::Completed);
        let id = session.id;
        let expected: Vec<_> = session
            .messages
            .iter()
            .filter(|message| message.role == MessageRole::User && !message.hidden)
            .map(|message| message.id)
            .collect();
        state.push_session(session);
        store.save(&mut state).unwrap();
        let latest = store
            .read_transcript_window(id, &TranscriptWindowTarget::Latest, 1, 4096, None)
            .unwrap()
            .unwrap();
        let content = store
            .read_transcript_window_with_options(
                id,
                &TranscriptWindowTarget::Latest,
                1,
                4096,
                None,
                true,
            )
            .unwrap()
            .unwrap();
        assert!(content.navigation.is_none());
        let index = store
            .read_transcript_window(id, &TranscriptWindowTarget::Navigation, 1, 4096, None)
            .unwrap()
            .unwrap();
        assert!(index.entries.is_empty());
        let navigation = index.navigation.as_ref().unwrap();
        assert_eq!(
            navigation
                .iter()
                .map(|turn| turn.message_id)
                .collect::<Vec<_>>(),
            expected
        );
        assert!(
            navigation
                .iter()
                .all(|turn| turn.prompt.chars().count() <= 400)
        );
        assert!(
            latest.entries.len() <= 1,
            "the index must not hydrate transcript bodies"
        );
        let target = navigation[1].message_id;
        assert!(
            latest
                .entries
                .iter()
                .all(|entry| entry.entry_id() != target)
        );
        let single = store
            .read_transcript_window(
                id,
                &TranscriptWindowTarget::Around { entry_id: target },
                1,
                4096,
                None,
            )
            .unwrap()
            .unwrap();
        assert_eq!(single.entries.len(), 1);
        assert_eq!(single.entries[0].entry_id(), target);
        let around = store
            .read_transcript_window(
                id,
                &TranscriptWindowTarget::Around { entry_id: target },
                4,
                4096,
                None,
            )
            .unwrap()
            .unwrap();
        assert!(
            around
                .entries
                .iter()
                .any(|entry| entry.entry_id() == target)
        );
        assert_eq!(
            around
                .navigation
                .unwrap()
                .iter()
                .map(|turn| turn.message_id)
                .collect::<Vec<_>>(),
            expected
        );
        let before = store
            .read_transcript_window(
                id,
                &TranscriptWindowTarget::Before {
                    cursor: TranscriptCursor {
                        seq: latest.entries[0].seq,
                        entry_id: latest.entries[0].entry_id(),
                    },
                },
                4,
                4096,
                None,
            )
            .unwrap()
            .unwrap();
        assert!(
            before.navigation.is_none(),
            "ordinary pages reuse the existing index"
        );
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn generated_image_windows_keep_blob_references_without_inline_data() {
        let large_inline = format!("data:image/png;base64,{}", "a".repeat(20_000));
        let generated = activity(ActivityKind::Tool, "Image Generation", None)
            .with_tool_name(Some("image_gen"))
            .with_image_urls(vec!["waku-blob:1234567890abcdef.png".into(), large_inline]);
        let compact = compact_activity(&generated);
        assert_eq!(compact.image_urls, vec!["waku-blob:1234567890abcdef.png"]);
        assert!(activity_payload(&generated, TranscriptPayloadField::ImageUrls).is_some());

        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let session_id = state.sessions[0].id;
        state.sessions[0].begin_turn("generate an image");
        state
            .session_mut(session_id)
            .unwrap()
            .transcript_blocks
            .push(TranscriptBlock {
                after_message: 1,
                turn_id: None,
                activities: vec![
                    activity(ActivityKind::Tool, "Image Generation", None)
                        .with_tool_name(Some("image_gen"))
                        .with_image_urls(vec![format!(
                            "data:image/png;base64,{}",
                            "a".repeat(20_000)
                        )]),
                ],
            });
        state.sessions[0].finish_active_turn(TurnStatus::Completed);
        store.save(&mut state).unwrap();
        let window = store
            .read_transcript_window(
                session_id,
                &TranscriptWindowTarget::Latest,
                64,
                u32::MAX,
                None,
            )
            .unwrap()
            .unwrap();
        let activity = window
            .entries
            .iter()
            .find_map(|entry| match &entry.data {
                TranscriptEntryData::Activity { activity, .. } => Some(activity),
                _ => None,
            })
            .unwrap();
        assert!(waku_protocol::blob::is_reference(&activity.image_urls[0]));
        std::fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn around_window_retains_oversized_anchor_with_ranged_content() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let session = &mut state.sessions[0];
        let session_id = session.id;
        let content = "🙂\"\\A<&>\u{2028}".repeat(2400);
        let display = "文字".repeat(1600);
        session.begin_turn(content.clone());
        let message = session.messages.last_mut().unwrap();
        message.display_content = Some(display.clone());
        let entry_id = message.id;
        store.save(&mut state).unwrap();

        let window = store
            .read_transcript_window_with_options(
                session_id,
                &TranscriptWindowTarget::Around { entry_id },
                1,
                4096,
                None,
                true,
            )
            .unwrap()
            .unwrap();
        assert!(!window.invalid_cursor);
        assert_eq!(window.entries.len(), 1);
        let entry = &window.entries[0];
        assert_eq!(entry.entry_id(), entry_id);
        assert!(serde_json::to_vec(entry).unwrap().len() + 2 <= 4096);
        let TranscriptEntryData::Message {
            message,
            content_window,
            ..
        } = &entry.data
        else {
            panic!("expected message entry");
        };
        let inline = &message.content;
        let inline_display = message.display_content.as_ref().unwrap();
        assert!(content.starts_with(inline));
        assert!(display.starts_with(inline_display));
        let continuation = content_window.as_ref().expect("content continuation");
        assert_eq!(continuation.len, inline.len() as u64);
        assert_eq!(continuation.total, content.len() as u64);
        for (field, prefix, expected) in [
            (TranscriptPayloadField::Content, inline, &content),
            (
                TranscriptPayloadField::DisplayContent,
                inline_display,
                &display,
            ),
        ] {
            let tail = store
                .read_transcript_payload(
                    session_id,
                    entry_id,
                    field,
                    Some(entry.revision),
                    prefix.len() as u64,
                    65536,
                )
                .unwrap()
                .unwrap();
            assert!(!tail.stale && tail.unavailable.is_none() && tail.complete);
            assert_eq!(format!("{prefix}{}", tail.content), *expected);
        }
        let mut oversized_metadata = entry.clone();
        assert!(fit_window_anchor(&mut oversized_metadata, 1).is_err());
        let latest = store
            .read_transcript_window_with_options(
                session_id,
                &TranscriptWindowTarget::Latest,
                1,
                4096,
                None,
                true,
            )
            .unwrap()
            .unwrap();
        assert_eq!(latest.entries.len(), 1, "latest must retain its last entry");
        assert_eq!(latest.entries[0].entry_id(), entry_id);
        assert!(serde_json::to_vec(&latest.entries[0]).unwrap().len() + 2 <= 4096);
        let TranscriptEntryData::Message {
            message: latest_message,
            content_window: latest_content_window,
            ..
        } = &latest.entries[0].data
        else {
            panic!("expected latest message entry");
        };
        assert_eq!(latest_message.content, *inline);
        assert_eq!(
            latest_message.display_content.as_ref(),
            Some(inline_display)
        );
        assert_eq!(
            latest_content_window.as_ref().unwrap().len,
            continuation.len
        );
        std::fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn payload_ranges_and_pruning() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let session_id = state.sessions[0].id;
        let output = "0123456789abcdef".repeat(64);
        state.sessions[0].begin_turn("q");
        state.sessions[0].transcript_blocks.push(TranscriptBlock {
            after_message: 1,
            turn_id: None,
            activities: vec![activity(ActivityKind::Command, "run", Some(&output))],
        });
        state.sessions[0].finish_active_turn(TurnStatus::Completed);
        store.save(&mut state).unwrap();

        let window = store
            .read_transcript_window(
                session_id,
                &TranscriptWindowTarget::Latest,
                64,
                u32::MAX,
                None,
            )
            .unwrap()
            .expect("indexed session");
        let activity_entry = window
            .entries
            .iter()
            .find(|entry| matches!(entry.data, TranscriptEntryData::Activity { .. }))
            .expect("activity entry");
        let TranscriptEntryData::Activity { activity, payloads } = &activity_entry.data else {
            unreachable!()
        };
        assert!(activity.output.is_none(), "window keeps payloads lazy");
        let descriptor = payloads
            .iter()
            .find(|descriptor| descriptor.field == TranscriptPayloadField::Output)
            .expect("output descriptor");
        assert_eq!(descriptor.bytes, output.len() as u64);

        let page = store
            .read_transcript_payload(
                session_id,
                activity_entry.entry_id(),
                TranscriptPayloadField::Output,
                None,
                10,
                20,
            )
            .unwrap()
            .expect("payload");
        assert_eq!(page.content, &output[10..30]);
        assert_eq!(page.total_bytes, output.len() as u64);
        assert!(!page.complete);

        // Prune the archived detail: descriptors survive, payloads go away.
        let connection = store.open().unwrap();
        connection
            .execute(
                "UPDATE sessions SET archived_at = 1 WHERE id = ?1",
                params![session_id.to_string()],
            )
            .unwrap();
        store
            .prune_archived_session_details(10, 8, Uuid::nil(), &HashSet::new())
            .unwrap();
        let pruned = store
            .read_transcript_payload(
                session_id,
                activity_entry.entry_id(),
                TranscriptPayloadField::Output,
                None,
                0,
                10,
            )
            .unwrap()
            .expect("payload");
        assert!(pruned.unavailable.is_some());
        std::fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn find_scans_messages_and_tool_outputs() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let session_id = state.sessions[0].id;
        let turn_id = state.sessions[0].begin_turn("findable question");
        state.sessions[0].transcript_blocks.push(TranscriptBlock {
            after_message: 1,
            turn_id: Some(turn_id),
            activities: vec![activity(
                ActivityKind::Command,
                "run",
                Some("tool says needle-in-output"),
            )],
        });
        state.sessions[0]
            .messages
            .push(crate::model::Message::new_for_turn(
                MessageRole::Assistant,
                "assistant says needle-in-message",
                turn_id,
            ));
        state.sessions[0].finish_active_turn(TurnStatus::Completed);
        store.save(&mut state).unwrap();

        let result = store
            .find_transcript(
                session_id,
                &TranscriptFindRequest {
                    session_id,
                    query: "needle".into(),
                    scopes: Vec::new(),
                    after: None,
                    cursor: None,
                    known_revision: None,
                },
            )
            .unwrap();
        assert!(result.complete);
        assert!(result.index_complete);
        assert_eq!(result.count, 2);
        let fields: Vec<TranscriptPayloadField> = result.matches.iter().map(|m| m.field).collect();
        assert!(fields.contains(&TranscriptPayloadField::Output));
        assert!(fields.contains(&TranscriptPayloadField::Content));

        // Scoped to conversation only: the tool output disappears.
        let scoped = store
            .find_transcript(
                session_id,
                &TranscriptFindRequest {
                    session_id,
                    query: "needle".into(),
                    scopes: vec![TranscriptFindScope::Conversation],
                    after: None,
                    cursor: None,
                    known_revision: None,
                },
            )
            .unwrap();
        assert_eq!(scoped.count, 1);
        std::fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn legacy_rows_convert_lazily() {
        let directory = temporary_directory();
        let store = store_in(&directory);
        let mut state = PersistedState::fresh(PathBuf::from("/tmp/project"));
        let session_id = state.sessions[0].id;
        state.sessions[0].begin_turn("legacy");
        state.sessions[0].finish_active_turn(TurnStatus::Completed);
        store.save(&mut state).unwrap();

        // Simulate a pre-index save: drop the normalized rows by hand.
        let connection = store.open().unwrap();
        for table in [
            "transcript_entries",
            "transcript_payloads",
            "transcript_turns",
            "transcript_heads",
        ] {
            connection
                .execute(
                    &format!("DELETE FROM {table} WHERE session_id = ?1"),
                    params![session_id.to_string()],
                )
                .unwrap();
        }
        drop(connection);

        assert!(
            store
                .read_transcript_window(
                    session_id,
                    &TranscriptWindowTarget::Latest,
                    4,
                    u32::MAX,
                    None,
                )
                .unwrap()
                .is_none()
        );
        assert_eq!(store.unconverted_transcripts(10).unwrap(), vec![session_id]);
        assert!(store.convert_transcript(session_id).unwrap());
        assert!(store.unconverted_transcripts(10).unwrap().is_empty());

        let window = store
            .read_transcript_window(
                session_id,
                &TranscriptWindowTarget::Latest,
                4,
                u32::MAX,
                None,
            )
            .unwrap()
            .expect("converted session");
        assert_eq!(window.entries.len(), 1);
        std::fs::remove_dir_all(directory).ok();
    }
}
