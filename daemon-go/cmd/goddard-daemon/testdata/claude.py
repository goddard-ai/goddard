#!/usr/bin/env python3
import json
import os
from pathlib import Path
import sys

assert not any(key.startswith(("GODDARD_", "WAKU_")) for key in os.environ)

def arg(name):
    return sys.argv[sys.argv.index(name)+1]

assert arg("--input-format") == arg("--output-format") == "stream-json"
assert arg("--permission-prompt-tool") == "stdio"
assert arg("--permission-mode") == "EXPECTED_MODE"
assert ("--dangerously-skip-permissions" in sys.argv) == (arg("--permission-mode") == "bypassPermissions")
assert arg("--model") == "model-a"
assert "--include-partial-messages" in sys.argv
if Path("named").exists():
    assert sys.argv.count("--append-system-prompt") == 1
    assert "goddard-fast" in arg("--append-system-prompt")
    agents = json.loads(arg("--agents"))
    assert len(agents) == 4 and "tools" not in agents["goddard-heavy"]
    fast = agents["goddard-fast"]
    assert fast["model"] == "fixture-fast" and fast["effort"] == "low"
    assert fast["tools"] == ["Read","Grep","Glob","LS","WebFetch","WebSearch"]
else:
    assert "--agents" not in sys.argv
session = arg("--session-id")

def send(kind, **attrs):
    print(json.dumps(dict(type=kind, session_id=session, **attrs)), flush=True)

prompt_count = 0
for line in sys.stdin:
    msg = json.loads(line)
    if msg["type"] == "user":
        if msg["message"]["content"][0]["text"] in ("early steer", "late steer"):
            assert prompt_count == 1 and msg["parent_tool_use_id"] is None and "steer" not in msg
            send("user", isReplay=True, message=msg["message"])
            continue
        prompt_count += 1
        Path("prompts").write_text(f"{prompt_count}\n")
        send("user", isReplay=True, message=msg["message"])
        if msg["message"]["content"][0]["text"] == "/compact":
            send("result", subtype="success", is_error=False, result="Compacted")
            continue
        if msg["message"]["content"][0]["text"] == "silent-failure":
            send("result", subtype="error_during_execution", is_error=True, result="fixture quota exhausted")
            continue
        send("stream_event", event={"type":"content_block_delta","delta":{"type":"text_delta","text":"Claude stream"}})
        send("assistant", message={"model":"main","usage":{"input_tokens":999,"iterations":[{"input_tokens":555},{"input_tokens":20,"cache_read_input_tokens":100,"cache_creation_input_tokens":4,"output_tokens":3}]},"content":[{"type":"text","text":"Claude stream"}]})
        send("assistant", message={"content":[{"type":"tool_use","id":"read-fixture","name":"Read","input":{"file_path":"fixture.txt"}}]})
        send("user", message={"content":[{"type":"tool_result","tool_use_id":"read-fixture","is_error":True,"content":"fixture missing"}]})
        if msg["message"]["content"][0]["text"] == "input":
            send("control_request",request_id="question",request={"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{"questions":[{"question":"Label?","header":"Release","options":[{"label":"fixture","description":"Fixture"}]}]}})
        else:
            send("control_request",request_id="approval",request={"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"fixture command"}})
    elif msg["type"] == "control_request":
        if msg["request"]["subtype"] == "set_model":
            assert msg["request"]["model"] == "model-b"
            Path("config-writes").write_text(json.dumps({"configId":"model","value":"model-b"}) + "\n")
            send("control_response",response={"request_id":"unrelated","subtype":"error"})
            send("control_response",response={"request_id":msg["request_id"],"subtype":"success"})
            continue
        assert msg["request"]["subtype"] == "interrupt"
        send("result",subtype="error_during_execution",is_error=True)
    elif msg["type"] == "control_response":
        reply = msg["response"]
        assert reply["subtype"] == "success"
        decision = reply["response"]
        if reply["request_id"] == "question":
            Path("input-answer").write_text(json.dumps(decision))
        else:
            if decision["behavior"] == "deny":
                continue
            assert decision["behavior"] == "allow"
        directory = Path.home() / ".claude" / "projects" / "fixture"
        directory.mkdir(parents=True, exist_ok=True)
        with (directory / (session + ".jsonl")).open("a") as transcript:
            print(json.dumps({"type":"assistant","uuid":f"42222222-0000-4000-8000-{prompt_count:012d}"}), file=transcript)
            print(json.dumps({"type":"ai-title","aiTitle":"Claude fixture title"}), file=transcript)
        send("result",subtype="success",is_error=False,result="Claude stream",modelUsage={"alias":{"canonicalModel":"main","contextWindow":200000},"helper":{"contextWindow":1000000}})
