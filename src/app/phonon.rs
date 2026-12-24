//! On-device English speech with Gradium's Phonon 31M checkpoint.

use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use anyhow::{Context as _, bail};
use futures::FutureExt;
use futures::future::{Either, select};
use futures::io::AsyncReadExt;
use futures::lock::Mutex;
use gpui::BackgroundExecutor;
use gpui::http_client::{AsyncBody, HttpClient, Request};
use ptts::checkpoint::{Checkpoint, ResolveOptions};
use ptts::preprocess::Lang;
use ptts::synth::{DeviceKind, Quant, SpeechOptions, Synth};

const MODEL_REVISION: &str = "0a1604157a6c659480e779361a61f809451d0d49";
const VOICES_URL: &str = "https://huggingface.co/gradium/phonon-voices/resolve/a0637bef1714e5a42545a52932fedd71ed9ed522/voices";
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(180);
const VOICE_BYTES: u64 = 256_136;

pub(super) struct Voice {
    pub id: &'static str,
    pub label: &'static str,
}

const DEFAULT_VOICE: Voice = Voice {
    id: "default",
    label: "Default",
};

pub(super) const VOICES: &[Voice] = &[
    DEFAULT_VOICE,
    Voice {
        id: "LMDIYE0Oa377Qh6Z",
        label: "Easton (US)",
    },
    Voice {
        id: "NbpkqMVS3CJeq2j8",
        label: "Zoey (US)",
    },
    Voice {
        id: "X6NceqF285Gr04gb",
        label: "Alfie (UK)",
    },
    Voice {
        id: "6PWnV0Nq4wu7RVBT",
        label: "Maeve (UK)",
    },
];

pub(super) fn voice_or_default(id: &str) -> &'static Voice {
    VOICES
        .iter()
        .find(|voice| voice.id == id.trim())
        .unwrap_or(&DEFAULT_VOICE)
}

// Share one loaded checkpoint across briefings and Boss speech. Holding the
// async lock through setup also coalesces simultaneous first-use downloads.
static ENGINE: LazyLock<Mutex<Option<Synth>>> = LazyLock::new(|| Mutex::new(None));

/// Returns 16-bit mono WAV. The calling speech pipelines run on the background executor.
pub(super) async fn synthesize_phonon(
    http: &Arc<dyn HttpClient>,
    executor: &BackgroundExecutor,
    voice: &Voice,
    text: &str,
) -> anyhow::Result<Vec<u8>> {
    let mut engine = ENGINE.lock().await;
    let dir = waku_client::persistence::phonon_model_directory().join(MODEL_REVISION);
    if engine.is_none() {
        let model_url =
            format!("https://huggingface.co/gradium/phonon-31m-en/resolve/{MODEL_REVISION}");
        for (file, bytes) in [
            ("config.json", 4_634),
            ("model.q8.gguf", 64_512_352),
            ("tokenizer.json", 277_967),
            ("default-voice.safetensors", VOICE_BYTES),
        ] {
            ensure_asset(http, executor, &model_url, &dir, file, bytes).await?;
        }
        let checkpoint = Checkpoint::resolve(
            &dir,
            ResolveOptions {
                quant: Quant::Q80,
                weights: None,
            },
        )
        .context("opening the Phonon checkpoint")?;
        let synth = checkpoint
            .builder(Lang::En)
            .device(DeviceKind::Cpu)
            .add_voice(DEFAULT_VOICE.id, dir.join("default-voice.safetensors"))
            .build()
            .context("loading the Phonon model")?;
        *engine = Some(synth);
    }
    let synth = engine.as_mut().expect("Phonon model loaded");
    if voice.id != DEFAULT_VOICE.id && !synth.voices().iter().any(|name| name == voice.id) {
        let dir = dir.join("voices");
        let file = format!("{}.safetensors", voice.id);
        ensure_asset(http, executor, VOICES_URL, &dir, &file, VOICE_BYTES).await?;
        synth
            .add_voice_file(voice.id, &dir.join(file))
            .with_context(|| format!("loading Phonon voice {}", voice.label))?;
    }

    let samples = synth
        .say_with(text, &SpeechOptions::default().voice(voice.id))
        .context("Phonon synthesis failed")?;
    if samples.is_empty() {
        bail!("Phonon returned no audio");
    }
    let mut wav = Vec::with_capacity(44 + samples.len() * 2);
    ptts::wav::write_pcm_as_wav(&mut wav, &samples, synth.sample_rate(), 1)?;
    Ok(wav)
}

async fn ensure_asset(
    http: &Arc<dyn HttpClient>,
    executor: &BackgroundExecutor,
    base_url: &str,
    dir: &Path,
    file: &str,
    expected_bytes: u64,
) -> anyhow::Result<()> {
    let target = dir.join(file);
    if target
        .metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() == expected_bytes)
    {
        return Ok(());
    }

    let request = Request::get(format!("{base_url}/{file}")).body(AsyncBody::empty())?;
    let exchange = async {
        let response = http.send(request).await?;
        let status = response.status();
        if !status.is_success() {
            bail!("Phonon download returned HTTP {status} for {file}");
        }
        let mut bytes = Vec::new();
        response
            .into_body()
            .take(expected_bytes + 1)
            .read_to_end(&mut bytes)
            .await?;
        if bytes.len() as u64 != expected_bytes {
            bail!("invalid download size for Phonon asset {file}");
        }
        anyhow::Ok(bytes)
    };
    futures::pin_mut!(exchange);
    let bytes = match select(exchange, executor.timer(DOWNLOAD_TIMEOUT).fuse()).await {
        Either::Left((result, _)) => result.with_context(|| format!("downloading {file}"))?,
        Either::Right(_) => bail!("Phonon download timed out for {file}"),
    };

    std::fs::create_dir_all(dir)?;
    let staged = target.with_extension(format!("{}.part", uuid::Uuid::new_v4()));
    let result = std::fs::write(&staged, bytes).and_then(|()| std::fs::rename(&staged, &target));
    if result.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    result.with_context(|| format!("saving Phonon asset {}", target.display()))
}
