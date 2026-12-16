// Read one candidate cache per line and emit the Rust daemon's decoded model
// array, or null when it would treat the cache as absent.
use std::io::{self, BufRead};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    for line in io::stdin().lock().lines() {
        let line = line?;
        let parsed = serde_json::from_str::<Vec<waku_protocol::model::ProviderModel>>(&line);
        let models = parsed.ok().filter(|models| !models.is_empty());
        println!("{}", serde_json::to_string(&models)?);
    }
    Ok(())
}
