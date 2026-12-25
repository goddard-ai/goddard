//! Compare search against a disposable SQLite fixture supplied by Go tests.
use std::io;
use std::path::PathBuf;
use uuid::Uuid;
use waku_protocol::persistence::SessionMessageSearchScope;
use waku_store::persistence::StateStore;

#[derive(serde::Deserialize)]
struct Request {
    path: PathBuf,
    query: String,
    scope: SessionMessageSearchScope,
    ids: Vec<Uuid>,
    last_turns: Option<usize>,
}

fn main() -> anyhow::Result<()> {
    let request: Request = serde_json::from_reader(io::stdin().lock())?;
    let result = StateStore::daemon(request.path).session_message_search(
        request.query,
        100,
        request.scope,
        Some(request.ids),
        request.last_turns,
    )()?;
    serde_json::to_writer(io::stdout().lock(), &result)?;
    Ok(())
}
