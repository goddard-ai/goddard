//go:build darwin || linux

package main

import (
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

func TestCursorCatalogOverWebSocket(t *testing.T) {
	root, migrations := prepareFixture(t)
	binary := filepath.Join(root, "cursor")
	program := `#!/usr/bin/env python3
import json, sys
assert sys.argv[1:] == ["acp"]
for line in sys.stdin:
 r=json.loads(line)
 if r["method"]=="initialize":
  assert r["params"]["clientCapabilities"]["_meta"]["parameterizedModelPicker"] is True
  result={"protocolVersion":1,"agentCapabilities":{},"authMethods":[]}
 elif r["method"]=="cursor/list_available_models": result={"models":[{"value":"model-1","name":"Model One","configOptions":[{"id":"fast","category":"model_config","currentValue":True}]}]}
 else: raise AssertionError(r)
 print(json.dumps({"jsonrpc":"2.0","id":r["id"],"result":result}),flush=True)
`
	if err := os.WriteFile(binary, []byte(program), 0700); err != nil {
		t.Fatal(err)
	}
	args := []string{"-test.run=^TestFixtureHelperProcess$", "--", "--fixture-dir", root, "--migration-dir", migrations, "--partial-provider-probe"}
	cmd := exec.Command(os.Args[0], args...)
	cmd.Env = append(os.Environ(), "GODDARD_FIXTURE_TEST_CHILD=1", "GODDARD_DAEMON_TOKEN=fixture-secret")
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = cmd.Process.Kill(); _ = cmd.Wait() })
	address := awaitCommandFixtureAddress(t, stdout)
	ws, _, err := websocket.DefaultDialer.Dial("ws://"+address+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer ws.Close()
	_ = ws.SetReadDeadline(time.Now().Add(10 * time.Second))
	if err = ws.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": fixtureSession}); err != nil {
		t.Fatal(err)
	}
	var frame map[string]any
	if err = ws.ReadJSON(&frame); err != nil || frame["type"] != "hello" {
		t.Fatalf("hello: %v", err)
	}
	requestID := "00000000-0000-4000-8000-000000000099"
	if err = ws.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": map[string]any{"type": "probeProvider", "provider": "cursor", "binaryOverride": binary, "discoverModels": true, "probeVersion": false}}); err != nil {
		t.Fatal(err)
	}
	for {
		if err = ws.ReadJSON(&frame); err != nil {
			t.Fatal(err)
		}
		if frame["type"] != "response" || frame["requestId"] != requestID {
			continue
		}
		outcome, _ := frame["outcome"].(map[string]any)
		payload, _ := outcome["payload"].(map[string]any)
		probe, _ := payload["probe"].(map[string]any)
		models, _ := probe["models"].([]any)
		if outcome["status"] != "ok" || len(models) != 1 {
			t.Fatalf("response: %+v", frame)
		}
		model, _ := models[0].(map[string]any)
		if model["id"] != "model-1" || model["default_service_tier"] != "fast" {
			t.Fatalf("model: %+v", model)
		}
		break
	}
}
