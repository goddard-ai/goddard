"""Local Phonon worker. JSON lines in/out; never sends text to a TTS service."""
import collections
import json
import sys
import threading
import time

condition = threading.Condition()
pending = collections.deque()
prepared = collections.deque()
# Includes the playing phrase and the phrase being synthesized ahead of it.
audio_slots = 0
MAX_PHRASE_SECONDS = 30
generation = int(sys.argv[2]) if len(sys.argv) > 2 else 0
paused = len(sys.argv) > 3 and sys.argv[3] == "1"
closed = False
output_lock = threading.Lock()


def emit(kind, **values):
    with output_lock:
        print(json.dumps(dict(type=kind, **values)), flush=True)


def finish(request):
    global audio_slots
    emit("utteranceFinished", generation=request["generation"], requestId=request.get("requestId"))
    with condition:
        audio_slots -= 1
        condition.notify_all()


def playable(current):
    with condition:
        condition.wait_for(lambda: closed or generation != current or not paused)
        return not closed and generation == current


def play():
    import sounddevice

    while True:
        with condition:
            condition.wait_for(lambda: closed or prepared)
            if closed:
                return
            request, chunks, sample_rate = prepared.popleft()
        current = request["generation"]
        underruns = 0
        try:
            if not chunks or not playable(current):
                continue
            # Open only after the complete phrase is ready. Inference may be
            # slower than real time; it must never starve an active device.
            with sounddevice.OutputStream(samplerate=sample_rate, channels=1,
                                          dtype="float32", latency="high") as speaker:
                first_playback = True
                step = max(1, sample_rate // 50)
                cancelled = False
                for chunk in chunks:
                    for offset in range(0, len(chunk), step):
                        with condition:
                            should_pause = paused
                            cancelled = closed or generation != current
                        if cancelled:
                            speaker.abort()
                            break
                        if should_pause:
                            # Drain the small device buffer, then suspend the
                            # stream instead of leaving it running empty.
                            speaker.stop()
                            if not playable(current):
                                speaker.abort()
                                cancelled = True
                                break
                            speaker.start()
                        if speaker.write(chunk[offset:offset + step]):
                            underruns += 1
                        if first_playback:
                            emit("playbackSubmitted", generation=current, at=time.monotonic(),
                                 notice=request.get("notice", False))
                            first_playback = False
                    if cancelled:
                        break
        except Exception as error:
            emit("error", generation=current, message=str(error))
        finally:
            if underruns:
                emit("playbackUnderrun", generation=current, count=underruns)
            # Release PCM before allowing another phrase to be synthesized.
            chunks.clear()
            finish(request)


def generate():
    global closed, audio_slots
    player = None
    try:
        import ptts
        import sounddevice  # Fail setup here if the device module is unavailable.

        # The public Apache-2.0 model is pinned by ptts.DEFAULT_MODEL.
        voice = sys.argv[1] if len(sys.argv) > 1 else "default"
        tts = ptts.TTS(lang="en", quant="q8", voice=voice)
        sample_rate = tts.sample_rate
        player = threading.Thread(target=play, daemon=True)
        player.start()
        emit("ready", sampleRate=sample_rate, voices=tts.voices)
        while True:
            with condition:
                condition.wait_for(lambda: closed or (pending and not paused and audio_slots < 2))
                if closed:
                    return
                request = pending.popleft()
                audio_slots += 1
            current = request["generation"]
            chunks = []
            queued = False
            try:
                if not playable(current):
                    continue
                tts.set_conditions({"duration_delta": request.get("durationDelta", 0)})
                samples = 0
                with tts.stream(request["text"], voice=request.get("voice") or None) as audio:
                    for chunk in audio:
                        if not playable(current):
                            break
                        if not len(chunk):
                            continue
                        if not chunks:
                            emit("firstAudio", generation=current, at=time.monotonic(),
                                 notice=request.get("notice", False))
                        samples += len(chunk)
                        if samples > sample_rate * MAX_PHRASE_SECONDS:
                            raise RuntimeError("Speech phrase exceeded the 30-second audio buffer limit")
                        chunks.append(chunk)
                with condition:
                    if not closed and generation == current:
                        prepared.append((request, chunks, sample_rate))
                        queued = True
                        condition.notify_all()
            except Exception as error:
                emit("error", generation=current, message=str(error))
            finally:
                if not queued:
                    chunks.clear()
                    finish(request)
    except Exception as error:
        emit("error", message=str(error))
        with condition:
            closed = True
            condition.notify_all()
    finally:
        if player is not None:
            player.join(timeout=2)


worker = threading.Thread(target=generate, daemon=True)
worker.start()
try:
    for line in sys.stdin:
        try:
            message = json.loads(line)
            with condition:
                kind = message["type"]
                if kind == "stop":
                    generation = message["generation"]
                    pending.clear()
                elif kind == "pause":
                    paused = True
                elif kind == "resume":
                    paused = False
                elif kind == "speak":
                    if message["generation"] == generation:
                        if len(pending) >= 32:
                            emit("error", generation=generation, message="Speech queue is full; remaining audio was discarded")
                        else:
                            pending.append(message)
                elif kind == "shutdown":
                    break
                condition.notify_all()
                if kind in ("stop", "pause", "resume"):
                    emit("controlApplied", control=kind, generation=generation)
        except Exception as error:
            emit("error", message=str(error))
finally:
    with condition:
        closed = True
        condition.notify_all()
    worker.join(timeout=2)
