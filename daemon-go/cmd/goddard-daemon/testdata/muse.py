#!/usr/bin/env python3
import json
import os
import sys
import uuid

assert sys.argv[1:] == ["serve"]
assert not any(key.startswith(("GODDARD_", "WAKU_")) for key in os.environ)
mode = "EXPECTED_MODE"
policy = {"ask": "promptUnmatched", "auto": "onRequest", "autoAcceptEdits": "promptUnmatched", "fullAccess": "allowAll"}[mode]
session = None
turn = None
commands = set()
acks = set()
model = None


def send(**msg):
    print(json.dumps(dict(jsonrpc="2.0", **msg)), flush=True)


def event(method, **params):
    send(method=method, params=dict(sessionId=session, **params))


def finish():
    item = dict(itemId="answer", kind="agentMessage", turnId=turn)
    event("item/started", item=item)
    event("item/delta", itemId="answer", delta="hello")
    event("item/completed", item=dict(item, text="hello world"))
    event("view/gap", after="before", next="cursor-" + turn)
    event("turn/completed", turnId=turn, terminal="completed", viewCursor="cursor-" + turn)


for line in sys.stdin:
    msg = json.loads(line)
    method = msg.get("method")
    p = msg.get("params")
    if not method:
        assert msg["result"] == {}
        acks.add(msg["id"])
        continue
    if method == "initialize":
        assert p["capabilities"]["requestedCapabilities"] == ["sessionMcp"]
        send(id=msg["id"], result=dict(serverInfo=dict(name="muse", version="2")))
        continue
    if method == "initialized":
        continue
    if method == "view/page":
        assert p == dict(direction="forward", limit=500, sessionId=session, cursor="before")
        usage = dict(sessionId=session, usedTokens=42, windowTokens=128000, viewCursor="after")
        send(id=msg["id"], result=dict(events=[dict(method="session/contextUsage", params=usage)]))
        continue
    command = p["commandId"]
    assert uuid.UUID(command).version == 7 and command not in commands
    commands.add(command)
    if session is None:
        session = p["sessionId"]
    assert session == p["sessionId"]
    result = dict(status="accepted", commandId=command)
    if method in ("session/start", "session/resume"):
        if method == "session/start":
            assert uuid.UUID(session).version == 7 and p["workspaceRoot"] == os.getcwd()
            assert p["approvalMode"] == policy
            model = p["modelId"]
        else:
            assert mode == "auto" and session == "muse-session" and p["cursor"] == "old"
        result["session"] = dict(sessionId=session)
    elif method == "session/setApprovalMode":
        assert p["mode"] == policy
    elif method == "session/setModel":
        model = p["model"]["modelId"]
    elif method == "turn/steer":
        assert p["expectedTurnId"] == "second" and p["input"] == [dict(type="text", text="bridge note")]
        assert "ifBusy" not in p and p["reasoningEffort"] == "high"
    elif method == "turn/start":
        turn = p["displayText"]
        assert p["ifBusy"] == "queue" and p["input"] == [dict(type="text", text=turn)]
        if turn == "first":
            assert model == "model-a"
        else:
            assert model == "model-b" and p["reasoningEffort"] == "high"
        event("turn/started", turnId="old-turn")
        event("turn/completed", turnId="old-turn", terminal="failed")
        send(id=msg["id"], result=dict(result, turnId=turn, disposition="queued" if turn == "second" else "started"))
        event("turn/completed", turnId="previous", terminal="failed")
        event("turn/started", turnId=turn)
        if turn == "first":
            send(id=90, method="approval/request", params=dict(sessionId=session, approvalId="review", currentRequirementId="required", toolName="shell", availableChoices=[dict(choiceId="allow", label="Once", decision="approved"), dict(choiceId="deny", decision="rejected")]))
        elif turn == "second":
            send(id=91, method="userInput/request", params=dict(sessionId=session, userInputId="label", questions=[dict(id="answer", question="Label?", options=[dict(label="fixture")], selection=dict(mode="single"))]))
        else:
            event("turn/completed", turnId=turn, terminal="failed", error=dict(message="fixture quota exhausted"), viewCursor="latest")
        continue
    elif method == "approval/decide":
        assert 90 in acks and p["requirementId"] == "required" and p["approvalId"] == "review" and p["choiceId"] == "allow"
        finish()
    elif method == "userInput/clarify":
        assert mode == "auto" and 91 in acks and p["userInputId"] == "label"
        assert p["clarification"] == dict(format="text", content="é" * 500)
        finish()
    elif method == "userInput/cancel":
        assert mode == "autoAcceptEdits" and 91 in acks and p["userInputId"] == "label"
        finish()
    elif method == "userInput/answer":
        assert mode in ("ask", "fullAccess")
        assert 91 in acks and p["userInputId"] == "label" and p["answers"] == [dict(questionId="answer", selectedLabel="fixture")]
        finish()
    else:
        raise AssertionError(method)
    send(id=msg["id"], result=result)
