//! Export the provider-independent launch text for the Go daemon.
//! Run from the repo root with mbx run -p waku-sessions --example export-subagents.
use serde_json::json;
use std::path::Path;
use waku_protocol::{model::ProviderKind, routing::RouteClassMap};
use waku_sessions::subagents;

fn main() -> anyhow::Result<()> {
    let spec = subagents::spec_for(ProviderKind::Codex, None, &RouteClassMap::new());
    let defaults = json!({
        "agents": spec.agents,
        "routing": subagents::routing_hint(&spec),
        "codex": subagents::codex_hint(&spec),
        "openCode": subagents::opencode_hint(&[]),
        "openCodeWithAgents": subagents::opencode_hint(&["{agents}".into()]),
    });
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../daemon-go/internal/subagents");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("defaults.json"),
        format!("{}\n", serde_json::to_string_pretty(&defaults)?),
    )?;
    std::fs::write(dir.join("pi.ts"), subagents::PI_EXTENSION_SOURCE)?;
    Ok(())
}
