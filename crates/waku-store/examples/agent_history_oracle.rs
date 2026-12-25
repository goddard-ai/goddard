//! Compare history search against a disposable SQLite fixture from Go tests.
use std::io;
use std::path::PathBuf;
use uuid::Uuid;
use waku_store::persistence::StateStore;

#[derive(serde::Deserialize)]
struct Request {
    path: PathBuf,
    terms: Vec<String>,
    after: Option<u64>,
    before: Option<u64>,
    limit: usize,
    offset: usize,
    ids: Vec<Uuid>,
}

fn main() -> anyhow::Result<()> {
    let request: Request = serde_json::from_reader(io::stdin().lock())?;
    let (rows, total) = StateStore::daemon(request.path).history_message_search(
        request.terms,
        request.after,
        request.before,
        request.limit,
        request.offset,
        Some(request.ids),
    )()?;
    let rows: Vec<_> = rows.into_iter().map(|row| serde_json::json!({
        "sessionId": row.session_id, "messageId": row.message_id, "source": row.source,
        "createdAt": row.created_at, "sentByTask": row.sent_by_task, "excerpt": row.excerpt,
        "excerptMatched": row.excerpt_matched, "matchedTerms": row.matched_terms,
        "matchedMessages": row.matched_messages, "titleMatched": row.title_matched, "score": row.score,
    })).collect();
    serde_json::to_writer(
        io::stdout().lock(),
        &serde_json::json!({"rows": rows, "total": total}),
    )?;
    Ok(())
}
