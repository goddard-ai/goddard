#!/usr/bin/env python3
"""Synthetic Codex app server for the packaged desktop request lifecycle."""
import json
import sys

thread = "attention-thread"
turn = "attention-turn"
scope = {"threadId": thread, "turnId": turn}


def emit(message):
    print(json.dumps(message), flush=True)


def notify(method, **params):
    emit({"method": method, "params": {**scope, **params}})


for line in sys.stdin:
    message = json.loads(line)
    method = message.get("method")
    request = message.get("id")
    if method == "initialize":
        emit({"id": request, "result": {}})
    elif method == "thread/start":
        emit({"id": request, "result": {"thread": {"id": thread}}})
    elif method == "turn/start":
        emit({"id": request, "result": {"turn": {"id": turn}}})
        notify("turn/started", turn={"id": turn, "status": "inProgress"})
        if message["params"].get("outputSchema"):
            notify("turn/completed", turn={"id": turn, "status": "completed"})
            continue
        emit({
            "id": "approval",
            "method": "item/commandExecution/requestApproval",
            "params": {**scope, "itemId": "example", "command": "example-command"},
        })
    elif method is None and request in ("approval", "scope", "input"):
        with open("decisions.jsonl", "a") as log:
            log.write(json.dumps(message) + "\n")
        notify("serverRequest/resolved", requestId=request)
        if request == "approval":
            emit({
                "id": "scope",
                "method": "item/tool/requestUserInput",
                "params": {
                    **scope,
                    "itemId": "scope",
                    "questions": [{"id": "note", "question": "Which project?"}],
                },
            })
        elif request == "scope":
            emit({
                "id": "input",
                "method": "item/tool/requestUserInput",
                "params": {
                    **scope,
                    "itemId": "ask",
                    "questions": [
                        {"id": "target", "question": "Which checkout?",
                         "options": [{"label": "Local"}, {"label": "Worktree"}]},
                        {"id": "note", "question": "What should be reviewed?"},
                    ],
                },
            })
        else:
            notify("item/agentMessage/delta", delta="Answers received")
            notify("turn/completed", turn={"id": turn, "status": "completed"})
