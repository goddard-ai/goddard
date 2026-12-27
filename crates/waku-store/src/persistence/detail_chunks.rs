//! Keep the two growing JSON arrays independent of the changing session header.
//! A small append affects the final chunk even within a single large activity.
//! All rows are read or replaced under the caller's SQLite transaction.
use super::*;

const CHUNK_BYTES: usize = 64 * 1024;

pub(super) struct Detail {
    header: String,
    blocks: String,
    turns: String,
}

impl Detail {
    pub(super) fn prepare(session: &AgentSession, split_tool_text: bool) -> io::Result<Self> {
        let blocks = if split_tool_text {
            serde_json::to_string(&BlocksWithoutToolText(&session.transcript_blocks))
        } else {
            serde_json::to_string(&session.transcript_blocks)
        }
        .map_err(to_io_error)?;
        Ok(Self {
            header: session_header(session)?,
            blocks,
            turns: serde_json::to_string(&session.turns).map_err(to_io_error)?,
        })
    }

    pub(super) fn write(
        mut self,
        tx: &rusqlite::Transaction<'_>,
        session: &AgentSession,
        checkpoints: &HashMap<usize, Checkpoint>,
        tool_text_fields: usize,
    ) -> io::Result<()> {
        // A checkpoint may have committed after this snapshot was prepared.
        if session.turns.iter().any(|turn| {
            checkpoints
                .get(&turn.turn_count)
                .is_some_and(|checkpoint| turn.checkpoint.as_ref() != Some(checkpoint))
        }) {
            let mut turns = session.turns.clone();
            for turn in &mut turns {
                if let Some(checkpoint) = checkpoints.get(&turn.turn_count) {
                    turn.checkpoint = Some(checkpoint.clone());
                }
            }
            self.turns = serde_json::to_string(&turns).map_err(to_io_error)?;
        }
        let key = session.id.to_string();
        let block_bytes = store_array(
            tx,
            &key,
            "transcript_blocks",
            &mut self.header,
            &self.blocks,
        )?;
        let turn_bytes = store_array(tx, &key, "turns", &mut self.header, &self.turns)?;
        tx.execute(
            UPSERT_SESSION_DETAIL,
            params![key, self.header, tool_text_fields, block_bytes, turn_bytes],
        )
        .map_err(to_io_error)?;
        Ok(())
    }
}

fn store_array(
    tx: &rusqlite::Transaction<'_>,
    key: &str,
    field: &str,
    header: &mut String,
    json: &str,
) -> io::Result<usize> {
    if json.len() <= CHUNK_BYTES {
        // Both pieces are already serialized. Keep small sessions in the legacy
        // row without parsing or serializing their contents a second time.
        debug_assert!(header.ends_with('}'));
        header.pop();
        header.push_str(",\"");
        header.push_str(field);
        header.push_str("\":");
        header.push_str(json);
        header.push('}');
        write_chunks(tx, key, field, "")?;
        return Ok(0);
    }
    write_chunks(tx, key, field, json)?;
    Ok(json.len())
}

pub(super) fn write_chunks(
    tx: &rusqlite::Transaction<'_>,
    key: &str,
    field: &str,
    mut json: &str,
) -> io::Result<()> {
    let mut position = 0usize;
    if !json.is_empty() {
        let mut upsert = tx
            .prepare_cached(
                "INSERT INTO session_detail_chunks(session_id, field, position, data)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(session_id, field, position) DO UPDATE SET data = excluded.data
             WHERE session_detail_chunks.data IS NOT excluded.data",
            )
            .map_err(to_io_error)?;
        while !json.is_empty() {
            let (part, rest) = json.split_at(json.floor_char_boundary(CHUNK_BYTES));
            upsert
                .execute(params![key, field, position, part])
                .map_err(to_io_error)?;
            json = rest;
            position += 1;
        }
    }
    tx.prepare_cached(
        "DELETE FROM session_detail_chunks WHERE session_id = ?1 AND field = ?2 AND position >= ?3",
    )
    .and_then(|mut statement| statement.execute(params![key, field, position]))
    .map_err(to_io_error)?;
    Ok(())
}

pub(super) fn restore<T: serde::de::DeserializeOwned>(
    connection: &Connection,
    key: &str,
    field: &str,
    bytes: usize,
    target: &mut T,
) -> io::Result<()> {
    if bytes == 0 {
        return Ok(());
    }
    let mut query = connection
        .prepare_cached(
            "SELECT position, data FROM session_detail_chunks
         WHERE session_id = ?1 AND field = ?2 ORDER BY position",
        )
        .map_err(to_io_error)?;
    let mut rows = query.query(params![key, field]).map_err(to_io_error)?;
    let mut json = String::new();
    let mut position = 0usize;
    let incomplete = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "incomplete session detail chunks",
        )
    };
    while let Some(row) = rows.next().map_err(to_io_error)? {
        if row.get::<_, usize>(0).map_err(to_io_error)? != position {
            return Err(incomplete());
        }
        json.push_str(
            row.get_ref(1)
                .map_err(to_io_error)?
                .as_str()
                .map_err(to_io_error)?,
        );
        position += 1;
    }
    if json.len() != bytes {
        return Err(incomplete());
    }
    *target = serde_json::from_str(&json).map_err(to_io_error)?;
    Ok(())
}

pub(super) fn delete(tx: &rusqlite::Transaction<'_>, key: &str) -> io::Result<()> {
    tx.execute(
        "DELETE FROM session_detail_chunks WHERE session_id = ?1",
        [key],
    )
    .map_err(to_io_error)?;
    Ok(())
}
