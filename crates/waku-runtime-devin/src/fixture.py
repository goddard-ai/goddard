#!/usr/bin/env python3
"""Deterministic external ACP peer: approval is the turn's release barrier."""
import os
import json
import sys
from pathlib import Path

assert not any(key.startswith(("GODDARD_", "WAKU_")) for key in os.environ)

pending = None
late_steer = None
prompt_count = 0
config = [
    {"id":"model", "name":"Model", "category":"model", "type":"select", "currentValue":"model-a", "options":[{"value":"model-a","name":"A"},{"value":"model-b","name":"B"},{"value":"ignored","name":"Ignored"},{"value":"no-response","name":"No response"}]},
    {"id":"thought_level", "name":"Effort", "category":"thought_level", "type":"select", "currentValue":"low", "options":[{"value":"low","name":"Low"},{"value":"high","name":"High"}]},
]

grok = Path(sys.argv[0]).name == "grok"
if grok:
    assert sys.argv[1:] in (["agent","stdio"],["agent","--reasoning-effort","high","stdio"])
    assert os.environ["GROK_OAUTH2_REFERRER"] == "waku"
    config = []

cursor = Path(sys.argv[0]).name == "cursor-agent"
if cursor:
    config[1]["id"] = "effort"
    config[1].pop("category")

agy = Path(sys.argv[0]).name == "agy"
if agy:
    config[0]["options"][1]["value"] = "model-b-high"

kimi = Path(sys.argv[0]).name == "kimi"
if kimi:
    config[1]["id"] = "thinking"
    config[1].pop("category")
    wire = Path(os.environ["KIMI_CODE_HOME"]) / "sessions/workspace/original/agents/main/wire.jsonl"
    wire.parent.mkdir(parents=True, exist_ok=True)
    wire.write_text(json.dumps({"type":"turn.ended","reason":"failed","error":{"message":"stale"}}) + "\n")

fx = Path(sys.argv[0]).name == "fx"
if fx:
    config.insert(0, {"id":"provider", "name":"Provider", "category":"model", "type":"select", "currentValue":"subscription", "options":[{"value":"subscription","name":"Subscription"},{"value":"gateway","name":"Gateway"}]})

droid = Path(sys.argv[0]).name == "droid"
if droid:
    assert sys.argv[1:] == ["exec", "--output-format", "acp"]
    config[1]["id"] = "reasoning_effort"
    config[1].pop("category")

def send(message):
    print(json.dumps(message), flush=True)

def reply(request, result):
    send({"jsonrpc": "2.0", "id": request["id"], "result": result})

def update(text):
    send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "original", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}}})

restore = Path("restore").exists()
def params_id(request):
    meta = request["params"]["_meta"]
    assert meta["requestId"] == meta["promptId"]
    return meta["promptId"]

attempts = []
for raw in sys.stdin:
    request = json.loads(raw)
    method = request.get("method")
    if method == "initialize":
        if cursor:
            assert request["params"]["clientCapabilities"]["_meta"]["parameterizedModelPicker"]
        caps = {"loadSession": restore}
        if Path("http-mcp-capable").exists():
            caps["mcpCapabilities"] = {"http": True}
        if restore and not cursor:
            caps["sessionCapabilities"] = {"resume": {}}
        reply(request, {"protocolVersion": 1, "agentCapabilities": caps, "authMethods": []})
    elif method in ("session/new", "session/resume", "session/load"):
        if Path("expect-stdio-mcp").exists():
            assert "FIXTURE_TOOL" not in os.environ
            servers = list(request["params"]["mcpServers"])
            if Path("http-mcp-capable").exists():
                remote = servers.pop()
                assert remote["type"] == "http" and remote["name"] == "goddard_remote"
                assert remote["url"].startswith("http://127.0.0.1:") and remote["url"].endswith("/mcp/remote")
                assert remote["headers"][0]["name"] == "Authorization" and remote["headers"][0]["value"].startswith("Bearer ")
                assert "upstream-only" not in json.dumps(remote)
            assert servers == [
                {"name":"goddard_probe","command":"/fixture/mcp","args":["--serve"],"env":[{"name":"FIXTURE_TOOL","value":"stdio-only"}]},
                {"name":"goddard_empty","command":"/fixture/empty","args":[],"env":[]},
            ]
        session = {"configOptions": config}
        if restore:
            assert request["params"]["sessionId"] == "original"
            assert Path(request["params"]["cwd"]).samefile(".")
            attempts.append(method)
            if Path(sys.argv[0]).name == "agy" and len(attempts) < 3:
                assert attempts == ["session/resume", "session/load"][:len(attempts)]
                send({"jsonrpc":"2.0", "id":request["id"], "error":{"code":-32603, "message":"busy", "data":{"fixture/retryable":method == "session/load"}}})
                continue
            assert attempts == (["session/load"] if cursor else ["session/resume", "session/load", "session/load"] if Path(sys.argv[0]).name == "agy" else ["session/resume"])
            # The employee subsequently launched in this directory starts fresh.
            Path("restore").unlink()
            update("historical ACP message")
        else:
            assert method == "session/new"
            session["sessionId"] = "original"
        if cursor:
            session["modes"] = {"currentModeId":"plan","availableModes":[{"id":"plan","name":"Plan"},{"id":"agent","name":"Agent"}]}
        if fx:
            session["modes"] = {
                "currentModeId": "plan",
                "availableModes": [{"id": name, "name": name} for name in ["plan", "ask", "code"]],
            }
        if droid:
            session["modes"] = {
                "currentModeId": "spec",
                "availableModes": [{"id": name, "name": name} for name in
                                   ["spec", "Normal", "auto-low", "auto-medium", "auto-high"]],
            }
        reply(request, session)
    elif method == "session/set_model":
        params = request["params"]
        assert grok and params["sessionId"] == "original"
        if params["modelId"] == "model-b":
            assert params["_meta"]["reasoningEffort"] == "high"
            with Path("config-writes").open("a") as writes:
                writes.write(json.dumps({"configId":"model","value":params["modelId"]}) + "\n")
                writes.write(json.dumps({"configId":"thought_level","value":params["_meta"]["reasoningEffort"]}) + "\n")
        else:
            assert params["modelId"] == "model-a"
        if Path("wrong-effort").exists():
            reply(request, {"modelId":params["modelId"],"reasoningEffort":"low"})
        else:
            reply(request, {"modelId":params["modelId"]})
    elif method == "session/set_mode":
        assert (droid or fx or agy or cursor) and request["params"]["sessionId"] == "original"
        Path("access-mode").write_text(request["params"]["modeId"])
        if Path("reject-mode").exists():
            send({"jsonrpc": "2.0", "id": request["id"], "error": {"code": -32602, "message": "mode refused"}})
        else:
            reply(request, {})
    elif method == "session/set_config_option":
        params = request["params"]
        Path("config-writes").open("a").write(json.dumps(params) + "\n")
        if params["value"] == "no-response":
            continue
        if fx and params["configId"] == "provider":
            assert params["value"] == "gateway"
            config[1]["options"] = [{"value":"vendor/model-b","name":"B"}]
        if params["value"] != "ignored":
            for option in config:
                if option["id"] == params["configId"]:
                    option["currentValue"] = params["value"]
        reply(request, {"configOptions": config})
    elif method == "session/prompt":
        if cursor:
            assert Path("access-mode").read_text() == "agent"
        if agy:
            assert Path("access-mode").read_text() == "default"
        if fx:
            assert Path("access-mode").read_text() == "ask"
            update("[context] fixture preamble")
            update("skill discovery warning: fixture preamble")
        if droid:
            assert Path("access-mode").read_text() == "Normal"
        text = request["params"]["prompt"][0]["text"]
        if text in ("early steer", "late steer"):
            assert pending and pending["id"] != request["id"]
            if grok:
                assert params_id(request) != params_id(pending)
            if text == "early steer":
                send({"jsonrpc":"2.0","method":"_cognition.ai/agent_stopped","params":{"cause":"interrupted_by_new_prompt"}})
                if grok:
                    send({"jsonrpc":"2.0","method":"_x.ai/session/prompt_complete","params":{"sessionId":"original","promptId":params_id(request),"stopReason":"cancelled"}})
                reply(request, {"stopReason": "end_turn" if cursor else "cancelled"})
            else:
                late_steer = request
            continue
        prompt_count += 1
        Path("prompts").write_text(f"{prompt_count}\n")
        if Path("advertise-compact").exists():
            if request["params"]["prompt"][0]["text"] == "/compact":
                reply(request, {"stopReason": "end_turn"})
                continue
            send({"jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": "original", "update": {"sessionUpdate": "available_commands_update",
                "availableCommands": [{"name": "compact", "description": "Compact context"}]}}})
        pending = request
        if grok:
            meta = request["params"]["_meta"]
            assert meta["requestId"] == meta["promptId"]
            send({"jsonrpc":"2.0","method":"_x.ai/session/prompt_complete","params":{"sessionId":"original","promptId":"unrelated","stopReason":"end_turn"}})
            if request["params"]["prompt"][0]["text"] == "silent-failure":
                context = {"sessionId":"original","promptId":meta["promptId"]}
                send({"jsonrpc":"2.0","method":"_x.ai/session/update","params":dict(context,update={"sessionUpdate":"turn_completed","stop_reason":"rate_limit"})})
                send({"jsonrpc":"2.0","method":"_x.ai/session/prompt_complete","params":dict(context,stopReason="end_turn")})
                reply(pending, {"stopReason":"end_turn"})
                pending = None
                continue
        if kimi and request["params"]["prompt"][0]["text"] == "silent-failure":
            import time
            reply(pending, {"stopReason":"end_turn"})
            pending = None
            time.sleep(0.08)
            with wire.open("a") as log:
                log.write(json.dumps({"type":"turn.ended","reason":"failed","error":{"message":"fixture quota exhausted"}}) + "\n")
            continue
        if droid and request["params"]["prompt"][0]["text"] == "change-mode":
            send({"jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": "original",
                "update": {"sessionUpdate": "current_mode_update", "currentModeId": "auto-high"},
            }})
            continue
        if request["params"]["prompt"][0]["text"] in ("refusal", "max_tokens", "max_turn_requests"):
            reply(pending, {"stopReason": request["params"]["prompt"][0]["text"]})
            pending = None
            continue
        if request["params"]["prompt"][0]["text"] == "lose-connection":
            sys.exit(1)
        if request["params"]["prompt"][0]["text"] in ("plan-first", "echo-first"):
            send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "original", "update": {"sessionUpdate": "usage_update", "used": 1, "size": 100}}})
            if request["params"]["prompt"][0]["text"] == "plan-first":
                update_value = {"sessionUpdate": "plan", "entries": []}
            else:
                update_value = {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "echo"}}
            send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "original", "update": update_value}})
        elif grok and request["params"]["prompt"][0]["text"] == "input":
            send({"jsonrpc":"2.0","id":"original-input","method":"_x.ai/ask_user_question","params":{"method":"x.ai/ask_user_question","params":{"sessionId":"original","questions":[
                {"id":"label","question":"Choose","options":[{"label":"fixture","preview":"Run fixture"}]},
                {"id":"notes","question":"Notes","options":[{"label":"None"}]}
            ]}}})
        elif cursor and request["params"]["prompt"][0]["text"] == "input":
            send({"jsonrpc":"2.0","id":"original-input","method":"cursor/ask_question","params":{"questions":[
                {"id":"label","prompt":"Choose a label","options":[{"label":"fixture"}]},
                {"id":"targets","prompt":"Select targets","allowMultiple":True,"options":[{"label":"one"},{"label":"two"}]},
                {"id":"ready","prompt":"Continue?"}
            ]}})
        elif request["params"]["prompt"][0]["text"] == "input":
            send({"jsonrpc":"2.0", "id":"original-input", "method":"elicitation/create", "params":{"sessionId":"original", "message":"Release label?", "requestedSchema":{"type":"object", "properties":{"label":{"type":"string"}}, "required":["label"]}}})
        elif request["params"]["prompt"][0]["text"] == "flood":
            for i in range(10000):
                update(str(i))
        else:
            update("before detach")
            send({"jsonrpc": "2.0", "id": "original-permission", "method": "session/request_permission", "params": {"sessionId": "original", "toolCall": {"toolCallId": "tool-original", "title": "controlled tool"}, "options": [{"optionId": "allow", "name": "Allow once", "kind": "allow_once"}]}})
    elif method == "session/cancel":
        if pending:
            reply(pending, {"stopReason": "cancelled"})
            pending = None
    elif request.get("id") == "original-permission" and "result" in request and pending:
        if request["result"].get("outcome", {}).get("outcome") == "selected":
            if late_steer:
                reply(pending, {"stopReason": "cancelled"})
                reply(late_steer, {"stopReason": "cancelled" if cursor else "end_turn"})
                late_steer = None
            else:
                reply(pending, {"stopReason": "end_turn"})
            pending = None

    elif request.get("id") == "original-input" and "result" in request and pending:
        Path("input-answer").write_text(json.dumps(request["result"]))
        reply(pending, {"stopReason": "end_turn"})
        pending = None
