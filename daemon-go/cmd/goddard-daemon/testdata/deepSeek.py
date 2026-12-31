#!/usr/bin/env python3
import base64
import hashlib
import json
import os
import struct
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

mode = "EXPECTED_MODE"
if sys.argv[1:] == ["web", "--help"]:
    print("--no-open" if mode != "auto" else "web")
    sys.exit()
if mode in ("ask", "auto"):
    assert sys.argv[-2]=="--patch"
    assert os.stat(sys.argv[-1]).st_mode & 0o077 == 0
    with open(sys.argv[-1]) as f:
        rows = json.load(f)
    assert "upstream-only" not in json.dumps(rows)
    assert all(row["name"]=="@deepseek-ai/dsh-mcp-client" and row["id"]==row["config"]["serverName"] for row in rows)
    remote, local = [row["config"] for row in rows]
    assert remote["transport"]=="streamable-http" and remote["url"].startswith("http://127.0.0.1:") and remote["url"].endswith("/mcp/remote")
    assert remote["headers"]["Authorization"].startswith("Bearer ")
    assert local=={"serverName":"goddard_probe","transport":"stdio","command":"/mock/command","args":["two words"],"env":{"PARAM":"value"}}
    del sys.argv[-2:]
assert sys.argv[1:] == ["web", "--host", "127.0.0.1", "--port", "0"] + ([] if mode == "auto" else ["--no-open"])
assert not any(key.startswith(("GODDARD_", "WAKU_")) for key in os.environ)
streams = {}
session = None
seq = 10
switched = False
recover = False


def send(channel, payload, rpc=None):
    data = json.dumps(dict(payload=payload, rpcId=rpc)).encode()
    length = len(data)
    header = bytes([length]) if length < 126 else struct.pack(">BH", 126, length)
    streams[channel].sendall(b"\x81" + header + data)


def event(kind, **data):
    global seq
    seq += 1
    send("mux", dict(type="session/event", sessionId=session, event=dict(seq=seq, type=kind, data=data)))


def finish():
    event("assistant/chunk", chunk=dict(type="text-delta", text="done"))
    event("assistant/message", message=dict(content=[dict(type="text", text="done")]), usage=dict(inputTokens=40, outputTokens=2))
    event("turn/end", reason=dict(kind="completed"))


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        channel = self.path.split(".")[-1]
        assert channel in ("mux", "host")
        key = self.headers["Sec-WebSocket-Key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
        streams[channel] = self.connection
        self.send_response(101)
        self.send_header("Upgrade", "websocket")
        self.send_header("Connection", "Upgrade")
        self.send_header("Sec-WebSocket-Accept", base64.b64encode(hashlib.sha1(key.encode()).digest()).decode())
        self.end_headers()
        if channel == "mux" and recover:
            send("mux", dict(type="session/subscribed", sessionId=session, lastSeq=seq+1))
        self.rfile.read(1)

    def do_POST(self):
        global session, switched, recover
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        method = req.get("method")
        p = req.get("payload", {})
        result = {}
        if method == "session.create":
            assert len(streams) == 2 and p["cwd"] == os.getcwd()
            assert p.get("agentPreset") == (None if mode == "auto" else "code review")
            session = p["sessionId"]
            if mode == "auto":
                assert session == "40000000-0000-4000-8000-000000000777"
            result = dict(sessionId=session)
        elif method == "session.history":
            result = dict(events=[dict(event=dict(seq=10))])
            if recover:
                failure = dict(kind="error", error=dict(message="fixture quota exhausted"))
                result["events"].append(dict(event=dict(seq=seq+1, type="turn/end", data=dict(reason=failure))))
        elif method == "session.models":
            result = dict(current=dict(provider="vendor"))
        elif method == "session.selectModel":
            assert p["provider"] == "vendor" and p["sessionId"] == session
            if p["model"] == "model-b":
                assert p["reasoningEffort"] == "high"
                switched = True
            else:
                assert p["model"] == "model-a"
        elif method == "commands/execute":
            permission = "danger-full-access" if mode == "fullAccess" else "workspace-write"
            assert p["args"] == dict(agentId=session, line="/permission " + permission, images=[])
            result = dict(result=dict(kind="success"))
        elif method == "session.prompt" and p["mode"] == "steer":
            assert switched and p["sessionId"] == session and p["content"] == [dict(type="text", text="bridge note")]
        elif method == "session.prompt":
            assert p["sessionId"] == session and p["mode"] == "queue"
            prompt = p["content"][0]["text"]
            assert switched == (prompt != "first")
            for sid, n in ((session, 10), ("unrelated", 900)):
                send("mux", dict(type="session/event", sessionId=sid, event=dict(seq=n, type="turn/end")))
            event("turn/start")
            if prompt == "first":
                send("host", dict(type="approval/requested", sessionId=session, approvalId="approval", toolName="bash", reason="test"), "rpc1")
            elif prompt == "second":
                send("host", dict(type="question/requested", sessionId=session, questions=[dict(id="answer", question="Label?", options=[dict(label="fixture")])]), "rpc2")
            else:
                recover = True
                streams["mux"].shutdown(2)
        else:
            assert self.path == "/api/respond" and req["type"] == "client-response"
            value = req["result"]["value"]
            if req["rpcId"] == "rpc1":
                assert value == dict(sessionId=session, outcome="allowed-once", approvalId="approval")
            else:
                assert req["rpcId"] == "rpc2"
                assert value == dict(sessionId=session, answer=dict(answers=[dict(id="answer", selected=["fixture"])]))
            finish()
        envelope = dict(type="server-response", rpcId=req["rpcId"], result=dict(ok=True, value=result)) if method else dict(accepted=True)
        self.send_response(200)
        self.end_headers()
        self.wfile.write(json.dumps(envelope).encode())


server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
print("dsh web: http://127.0.0.1:" + str(server.server_port), flush=True)
server.serve_forever()
