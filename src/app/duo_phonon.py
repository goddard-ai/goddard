"""Local Phonon worker. JSON lines in/out; never sends text to a TTS service."""
import collections
import json
import sys
import threading
import time

condition = threading.Condition()
pending = collections.deque()
generation = int(sys.argv[2]) if len(sys.argv) > 2 else 0
paused = len(sys.argv) > 3 and sys.argv[3] == "1"
closed = False
output_lock = threading.Lock()


def emit(kind, **values):
    with output_lock:
        print(json.dumps(dict(type=kind, **values)), flush=True)


def generate():
    global closed
    try:
        import ptts
        import sounddevice

        # The public Apache-2.0 model is pinned by ptts.DEFAULT_MODEL.
        # Loading once prewarms synthesis and keeps the model resident.
        voice = sys.argv[1] if len(sys.argv) > 1 else "default"
        tts = ptts.TTS(lang="en", quant="q8", voice=voice)
        emit("ready", sampleRate=tts.sample_rate, voices=tts.voices)
        while True:
            with condition:
                condition.wait_for(lambda: closed or (pending and not paused))
                if closed:
                    return
                request = pending.popleft()
                current = request["generation"]
            first_audio = True
            first_playback = True
            try:
                tts.set_conditions({"duration_delta": request.get("durationDelta", 0)})
                with tts.stream(request["text"], voice=request.get("voice") or None) as audio:
                    with sounddevice.OutputStream(samplerate=tts.sample_rate, channels=1,
                                                  dtype="float32", latency="low") as speaker:
                        for chunk in audio:
                            if first_audio:
                                emit("firstAudio", generation=current, at=time.monotonic(),
                                     notice=request.get("notice", False))
                                first_audio = False
                            # Bound queued playback to 20 ms writes so stop
                            # and popup pause do not wait for a whole sentence.
                            step = max(1, tts.sample_rate // 50)
                            cancelled = False
                            for offset in range(0, len(chunk), step):
                                with condition:
                                    condition.wait_for(lambda: closed or generation != current or not paused)
                                    cancelled = closed or generation != current
                                if cancelled:
                                    speaker.abort()
                                    break
                                speaker.write(chunk[offset:offset + step])
                                if first_playback:
                                    # This is device submission, not a claim
                                    # that physical audible onset was measured.
                                    emit("playbackSubmitted", generation=current, at=time.monotonic(),
                                         notice=request.get("notice", False))
                                    first_playback = False
                            if cancelled:
                                break
            except Exception as error:
                emit("error", generation=current, message=str(error))
            finally:
                emit("utteranceFinished", generation=current, requestId=request.get("requestId"))
    except Exception as error:
        emit("error", message=str(error))
        with condition:
            closed = True
            condition.notify_all()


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
