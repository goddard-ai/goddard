#!/usr/bin/env python3
import base64
import json
import os
from pathlib import Path
import sys

omp = Path(sys.argv[0]).name == "omp"
if Path("named").exists():
    assert not omp and sys.argv[-2]=="--extension"
    assert "goddardSubagents" in Path(sys.argv[-1]).read_text()
    assert os.environ.pop("GODDARD_PI_BINARY")==sys.argv[0]
    agents = json.loads(os.environ.pop("GODDARD_SUBAGENTS"))["agents"]
    assert len(agents)==4 and agents[1]["read_only"] and not agents[2]["read_only"]
    assert agents[1]["model"]=="fixture-fast" and agents[1]["effort"]=="low"
    del sys.argv[-2:]
assert sys.argv[1:] == ["--mode","rpc","--yolo" if omp else "--approve"]
assert omp or os.environ["PI_SKIP_VERSION_CHECK"]=="1"
assert not any(key.startswith(("GODDARD_", "WAKU_")) for key in os.environ)

def send(kind, **fields):
    print(json.dumps(dict(type=kind, **fields)),flush=True)

setup = (["negotiate_protocol"] if omp else []) + ["get_state","set_model","get_state"]
session_file = str(Path.cwd() / "new.jsonl")
prompts = ["first","second","failure"]
changes = ["set_model","set_thinking_level"]
for line in sys.stdin:
    req = json.loads(line)
    cmd = req["type"]
    if setup:
        assert cmd == setup.pop(0)
        if cmd == "switch_session":
            session_file = req["sessionPath"]
            assert json.loads(Path(session_file).read_text())["id"] == "pi-fixture"
        if cmd == "set_model":
            assert req["provider"]=="vendor" and req["modelId"]=="model-a"
        if cmd == "negotiate_protocol":
            assert req["protocolVersion"]==2
        send("response", id="unrelated", command=cmd, success=False)
        send("response", id=req["id"], command=cmd, success=True, data={"sessionId":"pi-fixture","sessionFile":session_file})
        continue
    if len(prompts)==2 and changes:
        assert cmd == changes.pop(0)
        if cmd == "set_model":
            assert req["provider"]=="vendor" and req["modelId"]=="model-b"
        else:
            assert req["level"]=="high"
        send("response", id="unrelated", command=cmd, success=False)
        send("response", id=req["id"], command=cmd, success=True, data={"contextWindow":128000})
        continue
    if not prompts and cmd == "prompt" and req["message"] == "/compact":
        send("response",id=req["id"],command=cmd,success=True)
        send("command_output",text="Compacted")
        send("response",id=req["id"],command=cmd,success=True,data={"agentInvoked":False})
        continue
    assert cmd == "prompt" and req["message"]==prompts.pop(0)
    if req["message"]=="failure":
        send("response",id=req["id"],command=cmd,success=False,error="fixture quota exhausted")
        continue
    send("response",id=req["id"],command=cmd,success=True)
    send("agent_start")
    send("tool_execution_start",toolCallId="read-fixture",toolName="Read",args={"path":"fixture.txt"})
    if req["message"] == "first":
        note = json.loads(next(sys.stdin))
        assert note["type"] == "steer" and note["id"] != req["id"] and note["message"] == "bridge note"
        send("response", id=note["id"], command="steer", success=True)
    send("agent_end",isTerminal=False)
    if omp:
        data=json.dumps(dict(type="tool_execution_end",toolCallId="read-fixture",isError=True,result="fixture missing")).encode()
        for i, part in enumerate((data[:17],data[17:])):
            send("rpc_chunk",index=i,count=2,byteLength=len(data),chunkId="chunks",data=base64.b64encode(part).decode())
    else:
        send("tool_execution_end",toolCallId="read-fixture",isError=True,result="fixture missing")
    send("message_start",message={"role":"assistant"})
    send("message_update",assistantMessageEvent={"type":"text_delta","delta":"done"})
    send("message_end",message={"role":"assistant","content":[{"type":"text","text":"done"}],"usage":{"totalTokens":42}})
    send("agent_end",isTerminal=True)
    if not omp:
        send("agent_settled")
