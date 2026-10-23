# Duo integration

The ClickUp feature is `17tj301ea03`. Duo is an ordinary persisted provider
session with installation-scoped ids derived from Boss's durable identity.
Its synthetic `ProjectKind::Duo` workspace is projectless in client surfaces;
it does not inherit the selected user project. Storage uses the daemon-owned
Boss workspace, outside the projectless archive/restore lifecycle. Check
`has_projectless_workspace` when routing storage operations; `is_projectless`
also includes Duo for UI selection. `BossOperation::Duo` opens the
singleton, accepts delegation only from that session, and accepts result
reports only from the active Boss. Both directions use the durable agent
prompt queue, preserving sender attribution and a request-id return path.
Employees keep their existing Boss supervision and cancellation semantics.
Duo may invoke Boss scripts only through its typed delegate adapter; other
script operations are rejected before dispatch. It receives no Boss authority.

The desktop owns shortcut registration and a GPUI `PopUp` input. It holds
draft text and an optional project reference until provider delivery. Popup
submissions keep a unique message id and draft revision through preparation
and queueing. A failed or abandoned preparation restores the matching draft;
if newer editing exists, its unsent predecessor is retained in the chat.
The @ menu
prepares its bounded visible rows on edit; rendering performs no discovery
or I/O. Provider/model controls and interruption use the existing transcript
and runtime path. macOS uses a nonactivating panel supplied by GPUI; Windows
uses GPUI's popup and saved foreground HWND. Native metadata identifies the
active application's display without capturing its contents.

Phonon runs in an owned Python subprocess after `uv` provisions pinned
`ptts==0.4.1` and `sounddevice==0.5.3` in a persistent Python 3.11 venv beside
the local app state under `duo-phonon/`. `uv venv` creates it, and `uv pip
install --python <venv-python> --link-mode copy` installs the pinned packages.
Do not discover a standalone interpreter with `uv run --with`: its environment
can be temporary and disappear when uv exits. Provisioning and installation
remain cancellable; failure messages identify their stage. Rust owns Python
directly, so cleanup
kills and reaps the process containing the resident model. The public default
English 31m model is pinned by ptts; no gated 40m model is provisioned.
Only completed sentences/bounded phrases leave the text buffer, preserving
the assistant text. The first chunk can leave at a clause after 80 bytes or
a word boundary after 160 bytes; later phrases are bounded at 320 bytes.
A short idle flush handles sentence-ending text before
long tool work. Speech commands carry a generation; stop clears pending
synthesis and the worker rejects late text from obsolete generations.
Control messages have a priority lane independent of text intake. At most
32 utterances are outstanding in Python; completion releases the next slot.
Additional text waits in Rust, proportional to the received reply, without
allocating synthesized audio or blocking the UI. Pausing a long response
therefore retains its remaining text instead of overflowing the native queue.
The Rust supervisor kills and reaps active inference on Stop before spawning
a replacement. [Phonon 0.4.1's `AudioStream.close`](https://github.com/gradium-ai/xn-ptts/blob/v0.4.1/ptts-pyo3/src/lib.rs#L519)
shares the mutex held by a
blocked `next` call, so it cannot provide independent cancellation. Idle
workers stay warm; canceling active speech reloads the model and can delay
the next utterance. Process epochs reject the retired worker's buffered
events, and completion ids distinguish idle from outstanding speech.
Playback buffers each complete phrase before opening the output device, using
the device's high-latency setting for scheduling headroom. A separate producer
prepares the next phrase during playback. At most two phrases own PCM slots,
including synthesis in progress, with a 30-second audio limit per phrase;
exceeding it reports an error rather than growing memory indefinitely. Native
decoder chunks are retained and written in order without overlap or truncation.
Slow inference can delay the next phrase but cannot starve playback mid-phrase.
Pause drains and stops the device stream before waiting, then restarts it on
resume. Stop still kills the owned worker, including both threads and buffered
PCM. Playback writes at most 20 ms at a time. That bound is not a measurement
of physical speaker silence or OS/device buffering. Device underruns are
counted per phrase and recorded in the `duo-audio` journal; buffering cannot
guarantee against OS scheduling or hardware failures.

Speech receives text only through the transcript's accepted-output gate.
Turn ids make submission echoes idempotent. Error speech owns a fresh audio
generation and survives the failed provider's subsequent exit; explicit
Stop speaking still mutes errors for that response. A mute before provider
startup follows the pending message id into its eventual turn; automatically
interrupting the previous turn neither adds nor removes that pending mute.
Settings/shortcut notices append independent speech chunks without settling
the response or flushing its partial text. Audio failures are visible without
recursively retrying speech. Disable has its own action, independent of
unsaved shortcut/speed validation.

`duo-latency` journal entries distinguish first LLM text, first speakable
text, first synthesized audio, and first device submission. Popup sends
start the clock at Enter. Worker `playbackSubmitted` is device submission,
not measured physical audible onset. Hotkey and audible-onset percentile
targets need an external/native focus and audio-loopback measurement.
Readiness and restarting events follow the worker revision, independently
of response generations. Utterance events still reject obsolete generations,
and notice/error speech is excluded from reply latency measurements.

Focused checks:

```sh
mbx check -p waku --lib
mbx test -p waku --lib duo_
mbx test -p waku --lib duo_phonon_interpreter_survives -- --ignored
mbx check -p waku-daemon -p waku-server -p waku-agent
mbx test -p waku-daemon --lib duo::tests
rustc --edition=2024 --test src/app/duo_speech/text.rs -o /tmp/goddard-duo-text-tests
/tmp/goddard-duo-text-tests
python3 scripts/test-duo-phonon.py
mbx run -p waku-protocol --bin export_types -- --check
python3 scripts/generate-boss-schema.py --check
```

The Rust cancellation regression runs the production supervisor and Python
worker with blocked external inference and device doubles, then proves a
fresh generation plays without releasing either old operation. It also
checks that stopping an idle worker preserves its resident model. Other Rust
regressions cover real submission RPC routing, draft recovery/acknowledgement,
stale turn events, pending-message mutes, and error playback ownership. A
paused 160-chunk burst verifies complete ordered playback, bounded native
intake, cancellation of the waiting backlog, and delayed readiness handling.
The Python cancellation check substitutes only external TTS/device boundaries;
it exercises the production worker's pause, queue discard, stale generation,
resume, and shutdown behavior. Native model synthesis and audio-device
submission were also exercised on Apple M2. A first synthesis during native
compilation took about 11.6 s; a later worker load/synthesize/device-submission
smoke check took about 3.6 s overall. These single samples do not establish
warm/cold distributions or meet the task's provisional targets.

Remaining acceptance requires the rebuilt app with real providers on both
macOS and Windows. Cover shortcut conflicts, repeated invocation, duplicate
sends, outside click/Escape, draft and mention lifetime, previous-app focus,
multiple monitors/scaling, Spaces/virtual desktops and supported full-screen
applications. Exercise provider failure, unavailable uv/model/voice/device,
stop before provider start, stop during queued synthesis, and Boss result
delivery while Duo is stopped. Measure first meaningful audible output and
stop-to-silence with loopback, separately from device-submission timestamps.
No Windows hardware or visual inspection was used in this task. Uniichat
memory adoption remains the separate evaluation task `17tj301ed6z`.
