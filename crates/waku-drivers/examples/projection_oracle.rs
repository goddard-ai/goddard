//! Headless differential-test oracle for native provider event projection.
use std::io::{self, Read};
use waku_drivers::driver::NativeEventProjection;
use waku_drivers::model::ProviderKind;

fn main() -> anyhow::Result<()> {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input)?;
    // A sequence of JSON objects shares one parser, including citation and item state.
    let deltas = serde_json::Deserializer::from_str(&input).into_iter::<serde_json::Value>();
    let mut projection = NativeEventProjection::default();
    projection.set_codex_thread(Some("thread".into()));
    let mut wire = Vec::new();
    for delta in deltas {
        for event in projection.project(ProviderKind::Codex, &delta?) {
            wire.push(waku_protocol::event_to_wire(event)?);
        }
    }
    println!("{}", serde_json::to_string(&wire)?);
    Ok(())
}
