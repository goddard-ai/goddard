//! Emit the shipped Boss roster from an isolated, empty workspace.
//! The Go daemon uses this as its first-run seed and allocates fresh IDs.
use anyhow::{Context, ensure};
use std::{io, path::PathBuf};
use waku_boss::BossService;

fn main() -> anyhow::Result<()> {
    let root = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .context("missing empty workspace")?,
    );
    ensure!(root.read_dir()?.next().is_none(), "workspace must be empty");
    let mut state = BossService::open(root)?.document();
    let original_ids = std::iter::once(state.identity.id)
        .chain(state.personas.iter().map(|persona| persona.id))
        .collect::<Vec<_>>();
    state.identity.name = "Atlas".into();
    let mut json = serde_json::to_string_pretty(&state)?;
    for (index, id) in original_ids.into_iter().enumerate() {
        let placeholder = uuid::Uuid::from_u128(index as u128 + 1);
        json = json.replace(&id.to_string(), &placeholder.to_string());
    }
    use std::io::Write as _;
    writeln!(io::stdout().lock(), "{json}")?;
    Ok(())
}
