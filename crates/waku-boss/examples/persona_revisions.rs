//! Emit the shipped persona catalogs for the Go daemon.
use std::{collections::BTreeMap, io};
use waku_protocol::boss::{PersonaDefaultRole, shipped_persona_revisions};

fn main() -> anyhow::Result<()> {
    let catalog = PersonaDefaultRole::ALL
        .iter()
        .map(|&role| {
            let revisions = shipped_persona_revisions(role)
                .iter()
                .map(|entry| serde_json::json!({"revision":entry.revision,"markdown":entry.markdown}))
                .collect::<Vec<_>>();
            (role, revisions)
        })
        .collect::<BTreeMap<_, _>>();
    serde_json::to_writer_pretty(io::stdout().lock(), &catalog)?;
    Ok(())
}
