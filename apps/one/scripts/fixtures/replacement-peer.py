#!/usr/bin/env python3
"""Record provider input for replacement and queued prompt recovery."""
import json
import sys
import uuid


def emit(message):
    print(json.dumps(message), flush=True)


thread = "replacement-thread"
for line in sys.stdin:
    message = json.loads(line)
    method = message.get("method")
    if method == "initialize":
        emit({"id": message["id"], "result": {}})
    elif method in ("thread/start", "thread/resume"):
        emit({"id": message["id"], "result": {"thread": {"id": thread}}})
    elif method == "turn/start":
        with open("received.jsonl", "a") as log:
            log.write(json.dumps(message) + "\n")
        turn = {"id": str(uuid.uuid4()), "status": "inProgress"}
        emit({"id": message["id"], "result": {"turn": turn}})
        params = {"threadId": thread, "turn": turn}
        emit({"method": "turn/started", "params": params})
        if message["params"]["input"][0]["text"] == "Wait for legacy steer":
            continue
        turn["status"] = "completed"
        emit({"method": "turn/completed", "params": params})
    elif method == "turn/steer":
        with open("received.jsonl", "a") as log:
            log.write(json.dumps(message) + "\n")
        assert message["params"]["expectedTurnId"] == turn["id"]
        if message["params"]["input"][0]["text"] == "Keep parked":
            emit({"id": message["id"], "error": {"code": -32602, "message": "Steer rejected"}})
            continue
        emit({"id": message["id"], "result": {"turnId": turn["id"]}})
        turn["status"] = "completed"
        emit({"method": "turn/completed", "params": params})
