//! Test oracle for interleaving Rust and Go broker transactions in an isolated root.
use serde::Deserialize;
use std::{
    io::{self, BufRead, Write},
    path::PathBuf,
};
use uuid::Uuid;
use waku_base::resource_broker::Broker;
use waku_protocol::resources::ResourceOperation;

#[derive(Deserialize)]
struct Request {
    task: Uuid,
    operation: ResourceOperation,
}

fn main() -> anyhow::Result<()> {
    let root = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .ok_or_else(|| anyhow::anyhow!("isolated broker root required"))?;
    let broker = Broker::at(root);
    let mut stdout = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = line?;
        let result = serde_json::from_str::<Request>(&line)
            .map_err(anyhow::Error::from)
            .and_then(|request| broker.operate(request.task, request.operation));
        let response = match result {
            Ok(status) => serde_json::json!({"ok": true, "status": status}),
            Err(error) => serde_json::json!({"ok": false, "error": format!("{error:#}")}),
        };
        serde_json::to_writer(&mut stdout, &response)?;
        writeln!(stdout)?;
        stdout.flush()?;
    }
    Ok(())
}
