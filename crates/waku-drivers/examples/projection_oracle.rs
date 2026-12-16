//! Headless differential-test oracle for native provider event projection.
use std::io::{self, Read};
use waku_drivers::driver::NativeEventProjection;
use waku_drivers::model::ProviderKind;

fn main() -> anyhow::Result<()> {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input)?;
    let delta: serde_json::Value = serde_json::from_str(&input)?;
    let mut projection = NativeEventProjection::default();
    projection.set_codex_thread(Some("thread".into()));
    let events = projection.project(ProviderKind::Codex, &delta);
    let wire = events
        .into_iter()
        .map(waku_protocol::event_to_wire)
        .collect::<Result<Vec<_>, _>>()?;
    println!("{}", serde_json::to_string(&wire)?);
    Ok(())
}
