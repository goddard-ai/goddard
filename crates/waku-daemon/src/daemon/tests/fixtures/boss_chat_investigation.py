#!/usr/bin/env python3
"""Controlled Codex peer for Boss Chat coordinator permissions."""
import json
from pathlib import Path
import sys
import uuid

root = Path(__file__).parent
for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    method = request["method"]
    params = request.get("params", {})
    result = {}
    if method == "thread/start":
        (root / "thread").write_text(json.dumps(params))
        result = {
            "thread": {"id": str(uuid.uuid4())},
            "cwd": params["cwd"],
            "approvalPolicy": params["approvalPolicy"],
            "sandbox": {"type": "dangerFullAccess"},
        }
    elif method == "turn/start":
        (root / "turn").write_text(json.dumps(params))
    print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)
