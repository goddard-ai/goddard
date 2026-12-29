#!/usr/bin/env python3
"""Complete replacement prompts and keep an independent record of provider input."""
import json
import sys


def emit(message):
    print(json.dumps(message), flush=True)


thread = "replacement-thread"
for line in sys.stdin:
    message = json.loads(line)
    method = message.get("method")
    if method == "initialize":
        emit({"id": message["id"], "result": {}})
    elif method == "thread/start":
        emit({"id": message["id"], "result": {"thread": {"id": thread}}})
    elif method == "turn/start":
        with open("received.jsonl", "a") as log:
            log.write(json.dumps(message) + "\n")
        turn = {"id": "replacement-turn", "status": "inProgress"}
        emit({"id": message["id"], "result": {"turn": turn}})
        params = {"threadId": thread, "turn": turn}
        emit({"method": "turn/started", "params": params})
        turn["status"] = "completed"
        emit({"method": "turn/completed", "params": params})
