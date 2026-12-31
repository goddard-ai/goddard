#!/usr/bin/env python3
import json
import os
import sys

assert sys.argv[1:] == ["--server","--stdio","--no-auto-update"]
assert not any(key.startswith(("GODDARD_", "WAKU_")) for key in os.environ)
session = "40000000-0000-4000-8000-000000000777"

def send(**message):
    body = json.dumps(dict(jsonrpc="2.0", **message)).encode()
    sys.stdout.buffer.write(f"Content-Length: {len(body)}\r\n\r\n".encode()+body)
    sys.stdout.buffer.flush()

def event(kind, **data):
    send(method="session.event", params={"sessionId":session,"event":{"type":kind,"data":data}})

def finish():
    event("assistant.message_delta", messageId="answer",deltaContent="done")
    event("assistant.message", messageId="answer",content="done")
    event("session.usage_info",currentTokens=42,tokenLimit=128000)
    event("session.idle",aborted=False)

switched = False
while True:
    header = sys.stdin.buffer.readline()
    if not header:
        break
    assert sys.stdin.buffer.readline()==b"\r\n"
    req = json.loads(sys.stdin.buffer.read(int(header.split(b":")[1])))
    method = req.get("method")
    params = req.get("params",{})
    if method=="connect":
        send(id=req["id"],result={"ok":True,"protocolVersion":3,"version":"fixture"})
    elif method in ("session.create","session.resume"):
        assert "mcpServers" not in params
        if os.path.exists("mcp"):
            path = os.path.expanduser("~/.copilot/mcp-config.json")
            assert os.stat(path).st_mode & 0o077 == 0
            with open(path) as f:
                servers = json.load(f)["mcpServers"]
            assert set(servers)=={"goddard_local","goddard_remote"}
            assert servers["goddard_local"]=={"command":"fixture-mcp","args":["serve"],"env":{"FIXTURE_VALUE":"local-only"}}
            remote = servers["goddard_remote"]
            assert remote["type"]=="http" and remote["url"].startswith("http://127.0.0.1:") and remote["url"].endswith("/mcp/remote")
            assert remote["headers"]["Authorization"].startswith("Bearer ")
            assert "upstream-only" not in json.dumps(servers) and "FIXTURE_VALUE" not in os.environ
        if os.path.exists("named"):
            agents = {a["name"]:a for a in params["customAgents"]}
            assert len(agents)==4 and "tools" not in agents["goddard-default"]
            fast = agents["goddard-fast"]
            assert fast["infer"] and fast["model"]=="fixture-fast" and fast["reasoningEffort"]=="low"
            assert fast["tools"]==["view","grep","glob","web_search","web_fetch"]
        else:
            assert "customAgents" not in params
        assert params["agent"] == "code review" and params["contextTier"] == "long_context"
        if method=="session.resume":
            assert params["sessionId"]==session
        assert params["model"]=="model-a" and params["streaming"] and params["requestPermission"] and params["requestUserInput"]
        send(id=req["id"],result={"sessionId":session})
    elif method=="session.model.switchTo":
        assert not switched and params=={"sessionId":session,"modelId":"model-b","reasoningEffort":"high","requireAvailable":True,"contextTier":"default"}
        switched = True
        send(id=req["id"]-1,result={"modelId":"stale"})
        send(id=req["id"],result={"modelId":"model-b","status":"completed"})
    elif method=="session.send":
        if params.get("mode") == "immediate":
            assert switched and params["prompt"] == "bridge note" and params["sessionId"] == session
            send(id=req["id"],result={"messageId":"steered"})
            continue
        assert switched == (params["prompt"]!="first")
        assert params["sessionId"]==session
        send(id=req["id"],result={"messageId":"sent"})
        event("assistant.turn_start")
        if params["prompt"]=="first":
            event("permission.requested",requestId="approval",permissionRequest={"kind":"shell","command":"fixture","managedApprovalRequired":True})
        elif params["prompt"]=="second":
            send(id=101,method="userInput.request",params={"sessionId":session,"question":"Label?","choices":["fixture"]})
        else:
            event("session.error",message="fixture quota exhausted")
    elif method=="session.permissions.handlePendingPermissionRequest":
        assert params=={"sessionId":session,"requestId":"approval","result":{"kind":"approve-once"}}
        send(id=req["id"],result={})
        event("session.error",errorType="model_call",message="retrying")
        finish()
    else:
        assert req["id"]==101 and req["result"]=={"answer":"fixture","wasFreeform":True}
        finish()
