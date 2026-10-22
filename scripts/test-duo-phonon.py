"""Exercise speech cancellation with deterministic external TTS/device doubles."""
import json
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
def event(**values): print(json.dumps(values), flush=True)
class TTS:
    sample_rate = 24000
    voices = ["default"]
    def __init__(self, **options): pass
    def set_conditions(self, conditions): pass
    @contextlib.contextmanager
    def stream(self, text, **options):
        event(type="synthesisStarted", text=text)
        yield ([0.0] * 480 for _ in range(100))
class Speaker:
    def __init__(self, **options): pass
    def __enter__(self): return self
    def __exit__(self, *args): pass
    def write(self, chunk): time.sleep(0.01)
    def abort(self): pass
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
            send(type="pause")
            until("controlApplied", control="pause")
            send(type="speak", generation=0, text="Discarded queued reply")
            send(type="stop", generation=1)
            until("controlApplied", control="stop", generation=1)
            # A synthesis message already in a pipe can arrive after stop.
            send(type="speak", generation=0, text="Late stale reply")
            send(type="speak", generation=1, text="Fresh reply")
            send(type="resume")
            until("playbackSubmitted", generation=1)
            self.assertEqual(
                [event["text"] for event in observed if event["type"] == "synthesisStarted"],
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


if __name__ == "__main__":
    unittest.main()
