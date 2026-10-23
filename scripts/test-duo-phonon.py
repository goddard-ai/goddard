"""Exercise speech cancellation with deterministic external TTS/device doubles."""
import json
import tempfile
from pathlib import Path
import queue
import subprocess
import sys
import threading
import unittest


class PhononCancellation(unittest.TestCase):
    def test_pause_stop_and_resume_never_replay_discarded_speech(self):
        script = Path(__file__).resolve().parents[1] / "src/app/duo_phonon.py"
        doubles = r'''
import contextlib, json, sys, time, types
def event(**values): emit(values.pop("type"), **values)
class TTS:
    sample_rate = 24000
    voices = ["default"]
    def __init__(self, **options): pass
    def set_conditions(self, conditions): pass
    @contextlib.contextmanager
    def stream(self, text, **options):
        event(type="synthesisStarted", text=text)
        yield ([text] * 480 for _ in range(100))
class Speaker:
    def __init__(self, **options): self.started = False
    def __enter__(self): return self
    def __exit__(self, *args): pass
    def write(self, chunk):
        if not self.started:
            event(type="playedText", text=chunk[0])
            self.started = True
        time.sleep(0.01)
    def abort(self): pass
    def stop(self): pass
    def start(self): pass
sys.modules["ptts"] = types.SimpleNamespace(TTS=TTS)
sys.modules["sounddevice"] = types.SimpleNamespace(OutputStream=Speaker)
'''
        process = subprocess.Popen(
            [sys.executable, "-u", "-c", doubles + "\n" + script.read_text()],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
        )
        messages = queue.Queue()
        observed = []

        def read():
            for line in process.stdout:
                messages.put(json.loads(line))

        reader = threading.Thread(target=read, daemon=True)
        reader.start()

        def send(**message):
            process.stdin.write(json.dumps(message) + "\n")
            process.stdin.flush()

        def until(kind, **fields):
            while True:
                event = messages.get(timeout=10)
                observed.append(event)
                self.assertNotEqual(event["type"], "error", event)
                if event["type"] == kind and all(event.get(key) == value for key, value in fields.items()):
                    return event

        try:
            until("ready")
            send(type="speak", generation=0, text="First reply")
            until("playbackSubmitted", generation=0)
            send(type="speak", generation=0, text="Discarded queued reply")
            until("synthesisStarted", text="Discarded queued reply")
            send(type="pause")
            until("controlApplied", control="pause")
            send(type="stop", generation=1)
            until("controlApplied", control="stop", generation=1)
            # A synthesis message already in a pipe can arrive after stop.
            send(type="speak", generation=0, text="Late stale reply")
            send(type="speak", generation=1, text="Fresh reply")
            send(type="resume")
            until("playbackSubmitted", generation=1)
            self.assertEqual(
                [event["text"] for event in observed if event["type"] == "playedText"],
                ["First reply", "Fresh reply"],
            )
            send(type="stop", generation=2)
            until("controlApplied", control="stop", generation=2)
            send(type="shutdown")
            process.wait(timeout=5)
            self.assertEqual(process.returncode, 0, process.stderr.read())
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
            process.stdin.close()
            process.stdout.close()
            process.stderr.close()
            reader.join(timeout=2)


class PhononBuffering(unittest.TestCase):
    def test_slow_synthesis_is_buffered_with_bounded_lookahead_and_exact_playback(self):
        script = Path(__file__).resolve().parents[1] / "src/app/duo_phonon.py"
        doubles = r'''
import contextlib, sys, time, types
from pathlib import Path
root = Path(sys.argv[1])
completed = set()
played = []
first_done = False
def event(kind, **values): emit(kind, **values)
def gate(name):
    deadline = time.monotonic() + 10
    while not (root / name).exists():
        if time.monotonic() > deadline: raise RuntimeError("gate timed out: " + name)
        time.sleep(0.005)
class TTS:
    sample_rate = 1000
    voices = ["default"]
    def __init__(self, **options): pass
    def set_conditions(self, conditions): pass
    @contextlib.contextmanager
    def stream(self, text, **options):
        index = int(text)
        if index == 3 and not first_done:
            raise RuntimeError("synthesized more than one phrase ahead")
        def chunks():
            yield [index] * 37
            if index == 1:
                event("synthesisWaiting")
                gate("synthesis")
            yield [index] * 43
            completed.add(index)
            event("synthesisFinished", index=index)
        yield chunks()
class Speaker:
    def __init__(self, **options): self.index = None
    def __enter__(self): return self
    def __exit__(self, *args):
        global first_done
        if self.index == 1: first_done = True
    def write(self, chunk):
        index = chunk[0]
        if index not in completed:
            raise RuntimeError("device opened before phrase synthesis completed")
        if self.index is None:
            self.index = index
            if index == 1:
                event("playbackWaiting")
                gate("playback")
        played.extend(chunk)
        event("samples", values=chunk)
        # Exercise underrun reporting without dropping or replaying samples.
        return len(played) == 20
    def abort(self): event("aborted")
    def stop(self): event("deviceStopped")
    def start(self): event("deviceStarted")
sys.modules["ptts"] = types.SimpleNamespace(TTS=TTS)
sys.modules["sounddevice"] = types.SimpleNamespace(OutputStream=Speaker)
'''
        with tempfile.TemporaryDirectory(prefix="duo-buffer-test-") as directory:
            process = subprocess.Popen(
                [sys.executable, "-u", "-c", doubles + "\n" + script.read_text(), directory],
                stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
            )
            messages = queue.Queue()
            observed = []

            def read():
                for line in process.stdout:
                    messages.put(json.loads(line))

            reader = threading.Thread(target=read, daemon=True)
            reader.start()

            def send(**message):
                process.stdin.write(json.dumps(message) + "\n")
                process.stdin.flush()

            def until(kind, **fields):
                while True:
                    event = messages.get(timeout=15)
                    observed.append(event)
                    self.assertNotEqual(event["type"], "error", event)
                    if event["type"] == kind and all(event.get(k) == v for k, v in fields.items()):
                        return event

            try:
                until("ready")
                for index in range(1, 4):
                    send(type="speak", generation=0, text=str(index), requestId=index)
                until("synthesisWaiting")
                self.assertFalse(any(e["type"] == "samples" for e in observed))
                Path(directory, "synthesis").touch()
                # Both events must occur while playback is held: the next
                # phrase can finish, but the third cannot start yet.
                while not ({"playbackWaiting", "synthesisFinished"} <= {
                    e["type"] for e in observed
                    if e["type"] == "playbackWaiting" or e.get("index") == 2
                }):
                    event = messages.get(timeout=15)
                    observed.append(event)
                    self.assertNotEqual(event["type"], "error", event)
                send(type="pause")
                until("controlApplied", control="pause")
                Path(directory, "playback").touch()
                until("deviceStopped")
                send(type="resume")
                until("deviceStarted")
                until("utteranceFinished", requestId=3)
                samples = [v for e in observed if e["type"] == "samples" for v in e["values"]]
                self.assertEqual(samples, [1] * 80 + [2] * 80 + [3] * 80)
                self.assertEqual([e["count"] for e in observed if e["type"] == "playbackUnderrun"], [1])
                send(type="shutdown")
                process.wait(timeout=5)
                self.assertEqual(process.returncode, 0, process.stderr.read())
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait()
                process.stdin.close()
                process.stdout.close()
                process.stderr.close()
                reader.join(timeout=2)


if __name__ == "__main__":
    unittest.main()
