#![cfg(target_os = "macos")]

#[path = "../../../src/completion_sound.rs"]
mod completion_sound;

#[test]
fn every_bundled_completion_sound_decodes() {
    for variant in waku_client::persistence::CompletionSound::ALL {
        let player = completion_sound::decode(variant)
            .unwrap_or_else(|error| panic!("{} should decode: {error}", variant.label()));
        // SAFETY: the player was initialized successfully with the embedded data.
        assert!(unsafe { player.duration() } > 0.0, "{}", variant.label());
    }
}
