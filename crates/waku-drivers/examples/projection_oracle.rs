//! Headless differential-test oracle for native provider event projection.
use std::io::{self, Read};
use waku_drivers::driver::NativeEventProjection;
use waku_drivers::model::ProviderKind;

fn main() -> anyhow::Result<()> {
    // No arguments preserves the original Codex delta interface.
    let mut args = std::env::args().skip(1);
    let provider = match args.next().as_deref() {
        None | Some("codex") => ProviderKind::Codex,
        Some("devin") => ProviderKind::Devin,
        Some(other) => anyhow::bail!("unsupported provider {other}"),
    };
    let request_id = args.next();
    let mut input = String::new();
    io::stdin().read_to_string(&mut input)?;
    // A sequence of JSON objects shares one parser, including citation and item state.
    let deltas = serde_json::Deserializer::from_str(&input).into_iter::<serde_json::Value>();
    let mut projection = NativeEventProjection::default();
    projection.set_codex_thread(Some("thread".into()));
    let mut wire = Vec::new();
    for delta in deltas {
        let delta = delta?;
        let events = match &request_id {
            Some(id) => projection
                .request(provider, id, &delta)
                .into_iter()
                .collect(),
            None => projection.project(provider, &delta),
        };
        for event in events {
            wire.push(waku_protocol::event_to_wire(event)?);
        }
    }
    println!("{}", serde_json::to_string(&wire)?);
    Ok(())
}
