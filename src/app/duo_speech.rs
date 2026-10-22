//! A resident, local Phonon worker. Process and pipe I/O stay off the UI thread.

use std::io::{BufRead, Write};
use std::process::{Command, Stdio};

const MAX_OUTSTANDING: usize = 32;

/// Readiness belongs to the worker, not to whichever reply was active when
/// its event was emitted. The caller separately fences replaced workers.
pub(super) fn current_event(event: &serde_json::Value, generation: u64) -> bool {
    matches!(event["type"].as_str(), Some("ready" | "restarting"))
        || event["generation"]
            .as_u64()
            .is_none_or(|source| source == generation)
}

/// Own the inference process directly. Phonon 0.4.1's AudioStream::close
/// waits on the same mutex as next(), so a blocked inference cannot be
/// cancelled from Python's control thread. Reaping this process is the hard
/// cancellation boundary; an idle model remains resident between replies.
struct InferenceProcess {
    child: std::process::Child,
    input: std::process::ChildStdin,
    reader: Option<std::thread::JoinHandle<()>>,
}

impl Drop for InferenceProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

impl InferenceProcess {
    fn spawn(
        interpreter: &str,
        voice: &str,
        script: &str,
        epoch: u64,
        generation: u64,
        paused: bool,
        events: smol::channel::Sender<(u64, serde_json::Value)>,
    ) -> anyhow::Result<Self> {
        let mut command = Command::new(interpreter);
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let mut child = command
            .args([
                "-u",
                "-c",
                script,
                voice,
                &generation.to_string(),
                if paused { "1" } else { "0" },
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let input = child.stdin.take().expect("piped Phonon stdin");
        let output = child.stdout.take().expect("piped Phonon stdout");
        let reader = std::thread::spawn(move || {
            for line in std::io::BufReader::new(output)
                .lines()
                .map_while(Result::ok)
            {
                if let Ok(event) = serde_json::from_str(&line) {
                    if events.try_send((epoch, event)).is_err() {
                        return;
                    }
                }
            }
            let _ = events.try_send((epoch, serde_json::json!({"type":"exited"})));
        });
        Ok(Self {
            child,
            input,
            reader: Some(reader),
        })
    }

    fn send(&mut self, message: &serde_json::Value) -> anyhow::Result<()> {
        writeln!(self.input, "{message}")?;
        self.input.flush()?;
        Ok(())
    }
}

fn supervise(
    interpreter: &str,
    voice: &str,
    script: &str,
    commands: smol::channel::Receiver<serde_json::Value>,
    controls: smol::channel::Receiver<serde_json::Value>,
    events: smol::channel::Sender<serde_json::Value>,
) -> anyhow::Result<()> {
    enum Input {
        Command(Result<serde_json::Value, smol::channel::RecvError>),
        Event(Result<(u64, serde_json::Value), smol::channel::RecvError>),
    }
    let (worker_events, receiver) = smol::channel::unbounded();
    let mut epoch = 0;
    let mut generation = 0;
    let mut paused = false;
    let mut request_id = 0_u64;
    let mut outstanding = std::collections::HashSet::new();
    let mut worker = InferenceProcess::spawn(
        interpreter,
        voice,
        script,
        epoch,
        generation,
        paused,
        worker_events.clone(),
    )?;
    loop {
        // Keep controls ahead of both synthesis and worker telemetry.
        let input = smol::block_on(futures_lite::future::or(
            async { Input::Command(controls.recv().await) },
            futures_lite::future::or(async { Input::Event(receiver.recv().await) }, async {
                // A full inference queue pauses intake, never discards the
                // reply. Controls and completions must remain serviceable.
                if outstanding.len() >= MAX_OUTSTANDING {
                    std::future::pending::<()>().await;
                }
                Input::Command(commands.recv().await)
            }),
        ));
        match input {
            Input::Command(Ok(mut message)) => {
                match message.get("type").and_then(|kind| kind.as_str()) {
                    Some("stop") => {
                        generation = message["generation"].as_u64().unwrap_or(generation);
                        if !outstanding.is_empty() {
                            // Drop kills/reaps the old model and releases its
                            // audio device before a replacement can speak.
                            drop(worker);
                            outstanding.clear();
                            epoch = epoch.wrapping_add(1);
                            let _ = events.try_send(
                                serde_json::json!({"type":"restarting", "generation":generation}),
                            );
                            worker = InferenceProcess::spawn(
                                interpreter,
                                voice,
                                script,
                                epoch,
                                generation,
                                paused,
                                worker_events.clone(),
                            )?;
                        }
                    }
                    Some("pause") => paused = true,
                    Some("resume") => paused = false,
                    Some("speak") => {
                        if message["generation"].as_u64() != Some(generation) {
                            continue;
                        }
                        request_id = request_id.wrapping_add(1);
                        message["requestId"] = request_id.into();
                        outstanding.insert(request_id);
                    }
                    Some("shutdown") => break,
                    _ => continue,
                }
                worker.send(&message)?;
            }
            Input::Event(Ok((source, mut event))) if source == epoch => {
                match event.get("type").and_then(|kind| kind.as_str()) {
                    Some("utteranceFinished") => {
                        if let Some(id) = event["requestId"].as_u64() {
                            outstanding.remove(&id);
                        }
                    }
                    Some("exited") => anyhow::bail!("the local Phonon worker exited"),
                    _ => {}
                }
                // Fence initialization and fatal errors too: their output
                // may already be queued on the UI when the user stops.
                if event.get("generation").is_none() {
                    event["generation"] = generation.into();
                }
                if events.try_send(event).is_err() {
                    break;
                }
            }
            Input::Event(Ok(_)) => {} // Retired worker's buffered output.
            Input::Command(Err(_)) | Input::Event(Err(_)) => break,
        }
    }
    Ok(())
}

pub(super) struct SpeechWorker {
    commands: smol::channel::Sender<serde_json::Value>,
    controls: smol::channel::Sender<serde_json::Value>,
}

impl Drop for SpeechWorker {
    fn drop(&mut self) {
        self.commands.close();
        self.controls.close();
    }
}

impl SpeechWorker {
    pub(super) fn start(events: smol::channel::Sender<serde_json::Value>, voice: String) -> Self {
        // Retain waiting text, proportional to the received reply, while the
        // supervisor bounds native work with MAX_OUTSTANDING. The UI cannot
        // block on speech or throw away text when playback is paused/slower.
        // No synthesized audio is retained in this queue.
        let (commands, receiver) = smol::channel::unbounded::<serde_json::Value>();
        // Control traffic cannot be blocked behind synthesized text. Its
        // tiny user-event messages have a separate priority lane.
        let (controls, control_receiver) = smol::channel::unbounded::<serde_json::Value>();
        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<()> {
                let mut command = Command::new("uv");
                if let Some(path) = waku_client::command_env::executable_search_path() {
                    command.env("PATH", path);
                }
                #[cfg(target_os = "windows")]
                {
                    use std::os::windows::process::CommandExt;
                    command.creation_flags(0x08000000);
                }
                let mut provisioning = command
                    .args([
                        "run",
                        "--no-project",
                        "--with",
                        "ptts==0.4.1",
                        "--with",
                        "sounddevice==0.5.3",
                        "python",
                        "-c",
                        "import sys; print(sys.executable)",
                    ])
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .stdout(Stdio::piped())
                    .spawn()?;
                loop {
                    if receiver.is_closed() {
                        let _ = provisioning.kill();
                        let _ = provisioning.wait();
                        return Ok(());
                    }
                    if provisioning.try_wait()?.is_some() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                let environment = provisioning.wait_with_output()?;
                anyhow::ensure!(
                    environment.status.success(),
                    "could not provision the Phonon Python environment"
                );
                let interpreter = String::from_utf8(environment.stdout)?;
                let interpreter = interpreter.trim();
                anyhow::ensure!(
                    !interpreter.is_empty(),
                    "Phonon Python interpreter is unavailable"
                );
                if receiver.is_closed() {
                    return Ok(());
                }
                supervise(
                    interpreter,
                    &voice,
                    include_str!("duo_phonon.py"),
                    receiver,
                    control_receiver,
                    events.clone(),
                )?;
                Ok(())
            })();
            if let Err(error) = result {
                let _ = events.try_send(serde_json::json!({"type":"error", "message":format!("Could not start local Phonon (uv is required): {error}")}));
            }
        });
        Self { commands, controls }
    }

    pub(super) fn send(&self, message: serde_json::Value) -> bool {
        if message.get("type").and_then(|value| value.as_str()) == Some("speak") {
            self.commands.try_send(message).is_ok()
        } else {
            self.controls.try_send(message).is_ok()
        }
    }
}

mod text;
pub(super) use text::SpeakableText;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::time::Duration;

    // Substitute only the native model and device. The production Python
    // worker, process supervisor, queues and generation fences stay real.
    const DOUBLES: &str = r#"
import contextlib, json, os, sys, time, types
current_text = ""
# Share the worker's output lock so fixture events cannot corrupt JSON lines.
def event(**v): emit(v.pop("type"), **v)
class TTS:
    sample_rate = 24000
    voices = ["default"]
    def __init__(self, **options): event(type="modelLoaded", pid=os.getpid())
    def set_conditions(self, conditions): pass
    @contextlib.contextmanager
    def stream(self, text, **options):
        global current_text
        current_text = text
        event(type="synthesisStarted", text=text)
        def chunks():
            if text == "blocked inference":
                event(type="inferenceBlocked")
                while True: time.sleep(0.01)
            yield [0.0] * 480
        yield chunks()
class Speaker:
    def __init__(self, **options): pass
    def __enter__(self): return self
    def __exit__(self, *args): pass
    def write(self, chunk):
        if current_text == "blocked device":
            event(type="deviceBlocked")
            while True: time.sleep(0.01)
    def abort(self): pass
sys.modules["ptts"] = types.SimpleNamespace(TTS=TTS)
sys.modules["sounddevice"] = types.SimpleNamespace(OutputStream=Speaker)
"#;

    struct Harness {
        worker: SpeechWorker,
        events: smol::channel::Receiver<Value>,
        thread: Option<std::thread::JoinHandle<anyhow::Result<()>>>,
    }

    impl Harness {
        fn new() -> Self {
            let (commands, receiver) = smol::channel::unbounded();
            let (controls, control_receiver) = smol::channel::unbounded();
            let (events, output) = smol::channel::unbounded();
            let script = format!("{DOUBLES}\n{}", include_str!("duo_phonon.py"));
            let thread = std::thread::spawn(move || {
                supervise(
                    "python3",
                    "default",
                    &script,
                    receiver,
                    control_receiver,
                    events,
                )
            });
            Self {
                worker: SpeechWorker { commands, controls },
                events: output,
                thread: Some(thread),
            }
        }

        fn until(&self, kind: &str) -> Vec<Value> {
            let mut observed = Vec::new();
            loop {
                let event = smol::block_on(futures_lite::future::or(
                    async { self.events.recv().await.expect("speech worker exited") },
                    async {
                        smol::Timer::after(Duration::from_secs(5)).await;
                        panic!("timed out waiting for {kind}")
                    },
                ));
                assert_ne!(event["type"], "error", "{event}");
                let found = event["type"] == kind;
                observed.push(event);
                if found {
                    return observed;
                }
            }
        }

        fn wait_for_backpressure(&self, submitted: usize) {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while self.worker.commands.len() > submitted - MAX_OUTSTANDING {
                assert!(
                    std::time::Instant::now() < deadline,
                    "speech intake stalled"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(self.worker.commands.len(), submitted - MAX_OUTSTANDING);
        }
    }

    impl Drop for Harness {
        fn drop(&mut self) {
            self.worker.controls.close();
            self.worker.commands.close();
            let result = self.thread.take().unwrap().join();
            if !std::thread::panicking() {
                result.unwrap().unwrap();
            }
        }
    }

    #[test]
    fn duo_paused_burst_retains_all_text_and_stop_discards_the_backlog() {
        let harness = Harness::new();
        let ready = harness.until("ready").pop().unwrap();
        // Simulate the UI handling readiness after another reply has started.
        assert!(current_event(&ready, 1));
        assert!(harness.worker.send(json!({"type":"pause"})));
        harness.until("controlApplied");
        let texts: Vec<_> = (0..160).map(|n| format!("sentence {n}")).collect();
        for text in &texts {
            assert!(
                harness
                    .worker
                    .send(json!({"type":"speak", "generation":0, "text":text}))
            );
        }
        harness.wait_for_backpressure(texts.len());
        // Control traffic still works while native inference is full.
        assert!(harness.worker.send(json!({"type":"resume"})));
        let mut spoken = Vec::new();
        for _ in &texts {
            for event in harness.until("utteranceFinished") {
                if event["type"] == "synthesisStarted" {
                    spoken.push(event["text"].as_str().unwrap().to_owned());
                }
                if event["type"] == "playbackSubmitted" {
                    assert!(
                        !current_event(&event, 1),
                        "retired reply audio was accepted"
                    );
                }
                assert_ne!(event["type"], "restarting");
            }
        }
        assert_eq!(spoken, texts);

        assert!(harness.worker.send(json!({"type":"pause"})));
        harness.until("controlApplied");
        for _ in 0..160 {
            assert!(
                harness
                    .worker
                    .send(json!({"type":"speak", "generation":0, "text":"discarded"}))
            );
        }
        harness.wait_for_backpressure(160);
        assert!(harness.worker.send(json!({"type":"stop", "generation":1})));
        let restarting = harness.until("restarting").pop().unwrap();
        assert!(current_event(&restarting, 2));
        assert!(
            harness
                .worker
                .send(json!({"type":"speak", "generation":1, "text":"fresh", "notice":true}))
        );
        assert!(harness.worker.send(json!({"type":"resume"})));
        let events = harness.until("utteranceFinished");
        assert!(events.iter().all(|event| event["text"] != "discarded"));
        assert!(
            events
                .iter()
                .any(|event| event["type"] == "synthesisStarted" && event["text"] == "fresh")
        );
        assert!(
            events
                .iter()
                .any(|event| event["type"] == "playbackSubmitted" && event["notice"] == true)
        );
    }

    #[test]
    fn duo_stop_reaps_blocked_inference_and_device_before_fresh_speech() {
        let harness = Harness::new();
        let mut process_id = harness
            .until("ready")
            .into_iter()
            .find(|event| event["type"] == "modelLoaded")
            .unwrap()["pid"]
            .as_i64()
            .unwrap();
        for (generation, text, blocked) in [
            (0, "blocked inference", "inferenceBlocked"),
            (1, "blocked device", "deviceBlocked"),
        ] {
            assert!(
                harness
                    .worker
                    .send(json!({"type":"speak", "generation":generation, "text":text}))
            );
            harness.until(blocked);
            assert!(harness.worker.send(json!({"type":"pause"})));
            harness.until("controlApplied");
            assert!(
                harness
                    .worker
                    .send(json!({"type":"stop", "generation":generation + 1}))
            );
            harness.until("restarting");
            #[cfg(unix)]
            {
                // SAFETY: signal 0 only checks existence of the known child;
                // it sends no signal and dereferences no pointers.
                assert_eq!(
                    unsafe { libc::kill(process_id as libc::pid_t, 0) },
                    -1,
                    "cancelled inference process is still alive"
                );
            }
            // A queued command from the retired turn must never start in
            // the replacement, even when it arrives after the stop.
            assert!(
                harness
                    .worker
                    .send(json!({"type":"speak", "generation":generation, "text":"stale"}))
            );
            let mut events = harness.until("controlApplied");
            // Model loading and the control reader run independently.
            if !events.iter().any(|event| event["type"] == "modelLoaded") {
                events.extend(harness.until("modelLoaded"));
            }
            process_id = events
                .iter()
                .find(|event| event["type"] == "modelLoaded")
                .unwrap()["pid"]
                .as_i64()
                .unwrap();
            assert!(
                events
                    .iter()
                    .all(|event| event["type"] != "synthesisStarted")
            );
            assert!(harness.worker.send(json!({"type":"resume"})));
            harness.until("controlApplied");
        }
        assert!(
            harness
                .worker
                .send(json!({"type":"speak", "generation":2, "text":"fresh"}))
        );
        let events = harness.until("utteranceFinished");
        assert!(
            events
                .iter()
                .any(|event| event["type"] == "playbackSubmitted" && event["generation"] == 2)
        );
        assert!(events.iter().all(|event| event["text"] != "stale"));
        // Stopping an idle worker must preserve its warmed model.
        assert!(harness.worker.send(json!({"type":"stop", "generation":3})));
        assert!(
            harness
                .until("controlApplied")
                .iter()
                .all(|event| event["type"] != "restarting")
        );
        assert!(
            harness
                .worker
                .send(json!({"type":"speak", "generation":3, "text":"warm"}))
        );
        assert!(
            harness
                .until("utteranceFinished")
                .iter()
                .any(|event| event["type"] == "playbackSubmitted" && event["generation"] == 3)
        );
    }
}
