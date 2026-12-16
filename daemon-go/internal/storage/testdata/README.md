These fixtures contain synthetic Rust `DaemonSettings` serialized with the
current debug build of `waku-protocol` at commit `0724731cc`:

- `rust-settings-default.json`: `DaemonSettings::default()`.
- `rust-settings-empty.json`: `serde_json::from_str::<DaemonSettings>("{}")`.

The Rust defaults for experiment flags depend on `debug_assertions`. No daemon,
user settings, or Keychain data was read to produce these fixtures. Regenerate
when the corresponding Rust defaults change and verify both cases separately:
their `qa_branch` values intentionally differ.
