# Duo

Duo is an experimental, ongoing assistant conversation that you can reach
while working in another app. It has its own history and provider/model
selection, separate from Boss. Project context applies to individual messages.

## Enable Duo

1. Make `uv` available on your PATH (`uv --version` should succeed).
2. Enable Boss in **Settings → Experiments**.
3. Open **Settings → General → Duo**. Choose a global shortcut, voice, and
   speaking speed, then select **Enable Duo**. The default shortcut is
   **Control + Alt + Space** (**Control + Option + Space** on macOS).
4. Wait for the local voice runtime to load. The first start downloads an
   persistent, isolated Python 3.11 environment, Phonon, and its English model.
   Later starts reuse that environment and the downloaded files. Shortcut
   conflicts and voice failures appear in Duo's settings and chat.

Goddard must remain running. Speech is synthesized locally, with no cloud TTS
fallback. The language model still uses the provider selected for Duo.

## Send a message

Press the configured shortcut to open the floating input. Type a message and
press **Enter** to send and return focus to your previous app.

For optional project context, type **@** and part of a project name. Use
**Up/Down** and **Enter** to select a project, then send your message. The
picker lists this desktop daemon's projects. The selection clears after
sending; messages without a mention have no selected project.

**Escape**, clicking outside, or pressing the shortcut again dismisses the
input and preserves the draft. Opening the input pauses speech; dismissing
without sending resumes it. Sending a new message interrupts Duo's current
response and discards its remaining speech.

If sending fails before delivery, Duo restores the message and its project
selection. If you have already started a newer draft, Duo keeps that draft
and retains the unsent message in the chat instead.

Open the command palette and choose **Open Duo** to read the conversation,
choose a provider/model, or use the playback controls:

- **Stop speaking** discards current and queued speech while the written
  reply continues. It also keeps a submitted reply silent if its provider
  has not started yet.
- **Stop response** interrupts the response and speech, keeping partial text.

Duo asks the existing Boss to supervise delegated work. Stopping Duo does
not cancel employees; request cancellation through Boss explicitly. Boss
returns relevant results to Duo, which decides whether to give you an update.

## Voice and speed

Duo sends completed sentences and useful opening clauses to Phonon while
the written reply is still arriving. Each short phrase is buffered before
playback, and the next phrase is prepared while it plays. Duo does not wait
for the full reply. On a busy machine, speech may start later or pause between
phrases while the next one is prepared.
Long replies retain their waiting text while speech catches up or the popup
pauses playback. Dismissing the popup resumes the remaining speech in order.

Use `default` or an English voice name from the
[Phonon voice catalog](https://github.com/gradium-ai/xn-ptts#voices).
Additional voices download on first use. The current integration uses the
public English Phonon 31m model; other language/model variants are not exposed.

Speed is a duration adjustment: `0` is normal, negative values are faster,
and positive values are slower. Start with `-0.3` or `0.3`; the supported
range is `-0.5` through `0.5`.

**Disable Duo** releases the shortcut and stops speech even if the settings
fields contain invalid edits. Your draft and last saved voice settings remain.
Invalid settings show an error while the current reply continues speaking.

## Desktop and latency limits

The popup uses the active application's display and native floating-window
behavior on macOS and Windows. OS focus restrictions, secure input, other
software's shortcuts, and exclusive full-screen applications can interfere.
Exclusive full-screen games are best effort. Normal desktop applications,
macOS full-screen Spaces, Windows borderless full-screen applications,
display scaling, and virtual desktops still require platform acceptance
testing for this experimental integration.

Startup and response latency depend on hardware, provider/model, tool work,
and whether Phonon is already loaded. The provisional latency targets have
not been established as end-to-end guarantees. Interrupting active speech
restarts the local voice worker, so the next utterance can incur model-loading
time. The model stays loaded between uninterrupted replies.
