//! Decoding the embedded completion sounds for desktop playback.

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_avf_audio::AVAudioPlayer;
use objc2_foundation::{NSData, NSError};
use waku_client::persistence::CompletionSound;

pub(crate) fn decode(sound: CompletionSound) -> Result<Retained<AVAudioPlayer>, Retained<NSError>> {
    let data = NSData::with_bytes(completion_sound_data(sound));
    // SAFETY: the initialized NSData contains the complete embedded audio payload.
    unsafe { AVAudioPlayer::initWithData_error(AVAudioPlayer::alloc(), &data) }
}

/// The bundled sounds' embedded MP3 payloads.
fn completion_sound_data(sound: waku_client::persistence::CompletionSound) -> &'static [u8] {
    match sound {
        CompletionSound::Bleep => include_bytes!("../assets/sounds/bleep.mp3").as_slice(),
        CompletionSound::Gentle => include_bytes!("../assets/sounds/gentle.mp3").as_slice(),
        CompletionSound::Bubble => include_bytes!("../assets/sounds/bubble.mp3").as_slice(),
        CompletionSound::Chime => include_bytes!("../assets/sounds/chime.mp3").as_slice(),
        CompletionSound::Retro => include_bytes!("../assets/sounds/retro.mp3").as_slice(),
        CompletionSound::Crystal => include_bytes!("../assets/sounds/crystal.mp3").as_slice(),
    }
}
