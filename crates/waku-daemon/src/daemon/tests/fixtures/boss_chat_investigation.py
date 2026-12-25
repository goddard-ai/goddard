#!/usr/bin/env python3
"""Controlled Codex peer for Boss Chat investigation admission."""
import json
from pathlib import Path
import sys
import uuid

root = Path(__file__).parent
(root / "started").touch()
assert "features.hooks=false" in sys.argv or (root / "normal").exists()
for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    method = request["method"]
    params = request.get("params", {})
    result = {}
    if method == "config/read":
        result = {"config": {
            "features": dict.fromkeys([
                "multi_agent", "multi_agent_v2", "plugins", "hooks", "apps",
                "skill_mcp_dependency_install", "memories", "code_mode", "network_proxy",
            ], False),
            "web_search": "disabled",
            "mcp_servers": {"external": {"enabled": True}} if (root / "mcp").exists() else {},
        }}
    elif method == "thread/start":
        (root / "thread").write_text(json.dumps(params))
        result = {
            "thread": {"id": str(uuid.uuid4())},
            "cwd": params["cwd"],
            "approvalPolicy": params["approvalPolicy"],
            "sandbox": {"type": "workspaceWrite" if (root / "unsafe").exists() else "readOnly"},
        }
    elif method == "turn/start":
        (root / "turn").write_text(json.dumps(params))
    print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)
