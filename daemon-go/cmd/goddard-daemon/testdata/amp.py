#!/usr/bin/env python3
import json
import os
import sys

assert not any(key.startswith(("GODDARD_", "WAKU_")) for key in os.environ)
assert sys.argv[1:] == ["--execute", "--no-archive-after-execute", "--stream-json-thinking",
                       "--stream-json-input", "--dangerously-allow-all", "--mode", "model-a"] + (["--fast"] if sys.argv[1]=="threads" else [])

def send(kind, **fields):
    print(json.dumps(dict(type=kind, session_id="T-fixture", **fields)), flush=True)

send("system", subtype="init")
for n, line in enumerate(sys.stdin):
    message = json.loads(line)
    assert message["type"] == "user"
    text = message["message"]["content"][0]["text"]
    if n == 0 and sys.argv[1] == "threads":
        history = '[{"role":"user","content":"café"}]'
        assert text.startswith(f"GODDARD_AMP_BRANCH_CONTEXT_V1 {len(history.encode())}\n{history}\n")
        assert text.endswith("GODDARD_AMP_CURRENT_PROMPT_V1 5\nfirst")
    else:
        assert text == ["first", "second", "failure", "/compact"][n]
    if n == 2:
        send("result", is_error=True, error="fixture quota exhausted")
        continue
    send("assistant", message={"content":[{"type":"thinking","thinking":"Looking"},
        {"type":"tool_use","id":"read-fixture","name":"Read","input":{"file_path":"fixture.txt"}}],
        "stop_reason":"tool_use"})
    if n == 0:
        note = json.loads(next(sys.stdin))
        assert note == {"type":"user","steer":True,"message":{"role":"user","content":[{"type":"text","text":"bridge note"}]}}
    send("user", message={"content":[{"type":"tool_result","tool_use_id":"read-fixture",
        "is_error":True,"content":"fixture missing"}]})
    send("assistant", message={"content":[{"type":"text","text":"done"}],
        "usage":{"input_tokens":40, "output_tokens":2},"stop_reason":"end_turn"})
