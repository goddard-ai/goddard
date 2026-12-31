//! Private pipe adapter for the native Phonon library. The One client owns
//! asset installation, model selection, cancellation and playback.
use std::env;
use std::error::Error;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use ptts::checkpoint::{Checkpoint, ResolveOptions};
use ptts::preprocess::Lang;
use ptts::synth::{DeviceKind, Quant, SpeechOptions};

const MAX_INPUT: u64 = 64 * 1024;

fn read_prompt(input: impl Read) -> Result<String, Box<dyn Error>> {
    let mut text = String::new();
    input.take(MAX_INPUT + 1).read_to_string(&mut text)?;
    if text.trim().is_empty() || text.len() as u64 > MAX_INPUT {
        return Err("invalid input size".into());
    }
    Ok(text)
}

fn synthesize() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let directory = PathBuf::from(args.next().ok_or("missing model")?);
    let voice = PathBuf::from(args.next().ok_or("missing voice")?);
    let text = read_prompt(io::stdin().lock())?;
    let checkpoint = Checkpoint::resolve(
        &directory,
        ResolveOptions {
            quant: Quant::Q80,
            weights: None,
        },
    )?;
    let synth = checkpoint
        .builder(Lang::En)
        .device(DeviceKind::Cpu)
        .add_voice("selected", voice)
        .build()?;
    let samples = synth.say_with(&text, &SpeechOptions::default().voice("selected"))?;
    if samples.is_empty() {
        return Err("empty waveform".into());
    }
    let mut wav = Vec::with_capacity(44 + samples.len() * 2);
    ptts::wav::write_pcm_as_wav(&mut wav, &samples, synth.sample_rate(), 1)?;
    io::stdout().lock().write_all(&wav)?;
    Ok(())
}

fn main() -> ExitCode {
    // Never print errors containing tokens or user-provided text.
    if synthesize().is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipe_input_is_bounded_utf8_and_never_trimmed() {
        let prompt = "This is a test.\n";
        assert_eq!(read_prompt(prompt.as_bytes()).unwrap(), prompt);
        assert!(read_prompt(&b" \n"[..]).is_err());
        assert!(read_prompt(&[0xff][..]).is_err());
        assert!(read_prompt(io::repeat(b'x')).is_err());
    }
}
