These fixtures contain synthetic Rust `DaemonSettings` serialized with the
current debug build of `waku-protocol` at commit `0724731cc`:

- `rust-settings-default.json`: `DaemonSettings::default()`.
- `rust-settings-empty.json`: `serde_json::from_str::<DaemonSettings>("{}")`.
- `rust-settings-inference.json`: a synthetic inference and legacy eval
  document serialized before credential absorption. Its placeholder values
  are invented for the test and are not credentials.
- `rust-settings-routing.json`: a synthetic routing document including legacy
  class and provider aliases and omitted optional targets.
- `rust-settings-custom-commands.json`: synthetic command definitions with
  omitted defaults, explicit options, attribution and multiline text.
- `rust-custom-command-icons.json`: the serialized Rust icon enum values.

The Rust defaults for experiment flags depend on `debug_assertions`. No daemon,
user settings, or Keychain data was read to produce these fixtures. Regenerate
when the corresponding Rust defaults change and verify both default cases:
their `qa_branch` values intentionally differ.
