//! Exercise Rust maintenance on a standalone SQLite snapshot from the Go tests.
//! Run in a fresh temporary directory. Never open a caller's database in place.
use std::collections::HashSet;
use std::fs::File;
use std::io;
use uuid::Uuid;
use waku_protocol::transcript::{TranscriptCursor, TranscriptPayloadField, TranscriptWindowTarget};
use waku_store::persistence::StateStore;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let task = Uuid::parse_str(
        &args
            .next()
            .ok_or_else(|| anyhow::anyhow!("missing task ID"))?,
    )?;
    let activity = args.next().map(|id| Uuid::parse_str(&id)).transpose()?;
    let anchor = args.next().map(|id| Uuid::parse_str(&id)).transpose()?;
    let pages = if args.next().as_deref() == Some("pages") {
        Some((
            Uuid::parse_str(
                &args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("missing before cursor"))?,
            )?,
            Uuid::parse_str(
                &args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("missing after cursor"))?,
            )?,
            Uuid::parse_str(&args.next().ok_or_else(|| anyhow::anyhow!("missing turn"))?)?,
        ))
    } else {
        None
    };
    let path = std::env::current_dir()?.join("maintained.db");
    let mut copy = File::create_new(&path)?;
    io::copy(&mut io::stdin().lock(), &mut copy)?;
    drop(copy);

    let store = StateStore::daemon(path);
    let window =
        || store.read_transcript_window(task, &TranscriptWindowTarget::Latest, 64, u32::MAX, None);
    let payload = |offset, limit| match activity {
        Some(id) => store.read_transcript_payload(
            task,
            id,
            TranscriptPayloadField::Output,
            None,
            offset,
            limit,
        ),
        None => Ok(None),
    };
    let before = window()?;
    let around = anchor
        .map(|entry_id| {
            store.read_transcript_window_with_options(
                task,
                &TranscriptWindowTarget::Around { entry_id },
                1,
                4096,
                None,
                true,
            )
        })
        .transpose()?
        .flatten();
    let latest_bounded = if anchor.is_some() {
        store.read_transcript_window_with_options(
            task,
            &TranscriptWindowTarget::Latest,
            1,
            4096,
            None,
            true,
        )?
    } else {
        None
    };
    let pages = pages
        .map(|(before_id, after_id, turn_id)| -> anyhow::Result<_> {
            let read = |target| {
                store.read_transcript_window_with_options(task, &target, 1, 4096, None, true)
            };
            Ok(serde_json::json!({
                "before": read(TranscriptWindowTarget::Before { cursor: TranscriptCursor { seq: 4, entry_id: before_id } })?,
                "after": read(TranscriptWindowTarget::After { cursor: TranscriptCursor { seq: 2, entry_id: after_id } })?,
                "turn": read(TranscriptWindowTarget::Turn { turn_id, after: None })?,
            }))
        })
        .transpose()?;
    let range = payload(10, 20)?;
    let pending = store.unconverted_transcripts(10)?;
    let boss_project = Uuid::parse_str("00000000-0000-4000-8000-000000000009")?;
    let prune = || store.prune_archived_session_details(10, 8, boss_project, &HashSet::new());
    let pruned = prune()?;
    let repeated = prune()?;
    println!(
        "{}",
        serde_json::json!({
            "pending": pending,
            "before": before,
            "around": around,
            "latestBounded": latest_bounded,
            "pages": pages,
            "range": range,
            "after": window()?,
            "payload": payload(0, 10)?,
            "pruned": pruned,
            "repeated": repeated
        })
    );
    Ok(())
}
