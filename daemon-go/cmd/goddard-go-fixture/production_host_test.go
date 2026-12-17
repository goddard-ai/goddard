//go:build darwin || linux

package main

import (
	"context"
	"database/sql"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/gorilla/websocket"
)

// This exercises the production host and its actual Codex adapter with a
// deterministic app-server peer. No provider credentials or network are used.
func TestFixtureProcessWithProductionCodexHost(t *testing.T) {
	hostBinary := os.Getenv("GODDARD_RUNTIME_HOST_BINARY")
	if hostBinary == "" {
		t.Skip("set GODDARD_RUNTIME_HOST_BINARY to the production runtime host")
	}
	t.Setenv("GODDARD_AGENT_TOKEN", "synthetic-agent-token")
	t.Setenv("GODDARD_DAEMON_ADDRESS", "synthetic-daemon-address")
	root, migrations := prepareFixture(t)
	hostRoot := filepath.Join(t.TempDir(), "runtime")
	codexFixture, err := os.ReadFile("../../../crates/waku-runtime-codex/tests/app_server_fixture.py")
	if err != nil {
		t.Fatal(err)
	}
	codexBinary := filepath.Join(root, "codex-fixture")
	if err = os.WriteFile(codexBinary, codexFixture, 0700); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		// The host belongs to this test's unique namespace; drain it even if
		// an assertion failed while its provider was active.
		ctx, cancel := context.WithTimeout(context.Background(), 8*time.Second)
		defer cancel()
		for ctx.Err() == nil {
			cmd := exec.CommandContext(ctx, hostBinary, "drain", "--root", hostRoot, "--namespace", "go-process-e2e", "--policy", "forced")
			out, err := cmd.Output()
			if err == nil && strings.Contains(string(out), `"report":"drained"`) {
				return
			}
			if _, err = runtimeipc.ReadEndpoint(hostRoot); err != nil {
				return
			}
			time.Sleep(50 * time.Millisecond)
		}
		t.Error("test runtime host did not drain")
	})
	connect := func() (*exec.Cmd, *websocket.Conn) {
		t.Helper()
		cmd, stdout := startFixture(t, root, migrations, hostRoot, "", hostBinary)
		var ready struct {
			Address      string `json:"address"`
			Experimental bool   `json:"experimental"`
		}
		if err := json.NewDecoder(stdout).Decode(&ready); err != nil || !ready.Experimental {
			t.Fatalf("fixture readiness: %+v %v", ready, err)
		}
		client, _, err := websocket.DefaultDialer.Dial("ws://"+ready.Address+"/v1", nil)
		if err != nil {
			t.Fatal(err)
		}
		_ = client.SetReadDeadline(time.Now().Add(15 * time.Second))
		if err = client.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": fixtureSession}); err != nil {
			t.Fatal(err)
		}
		var hello map[string]any
		if err = client.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
			t.Fatalf("hello: %+v %v", hello, err)
		}
		return cmd, client
	}
	const runtime = "00000000-0000-4000-8000-000000000042"
	send := func(client *websocket.Conn, requestID, runtimeID string, command map[string]any) []map[string]any {
		t.Helper()
		var observed []map[string]any
		if err := client.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureSession, "runtimeId": runtimeID, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var item map[string]any
			if err := client.ReadJSON(&item); err != nil {
				t.Fatal(err)
			}
			if item["type"] == "event" {
				observed = append(observed, item)
			}
			if item["type"] == "response" && item["requestId"] == requestID {
				outcome, ok := item["outcome"].(map[string]any)
				if !ok || outcome["status"] != "ok" {
					t.Fatalf("command response: %+v", item)
				}
				if command["type"] == "applyOptions" {
					payload, ok := outcome["payload"].(map[string]any)
					if !ok || payload["applied"] != true {
						t.Fatalf("configuration was not accepted: %+v", item)
					}
				}
				return observed
			}
		}
	}
	options := map[string]any{"provider": "codex", "binary": codexBinary, "cwd": root, "mode": "autoAcceptEdits", "computerUseEnabled": false}
	first, client := connect()
	send(client, "00000000-0000-4000-8000-000000000043", runtime, map[string]any{"type": "start", "options": options})
	var inherited []string
	environment, err := os.ReadFile(filepath.Join(root, "provider-environment.json"))
	if err != nil {
		t.Fatal(err)
	}
	if err = json.Unmarshal(environment, &inherited); err != nil {
		t.Fatal(err)
	}
	names := make(map[string]bool, len(inherited))
	for _, name := range inherited {
		names[name] = true
	}
	if names["GODDARD_AGENT_TOKEN"] || names["GODDARD_DAEMON_ADDRESS"] || names["GODDARD_DAEMON_TOKEN"] {
		t.Fatalf("unexpected provider environment names: %v", inherited)
	}
	turn, message := "00000000-0000-4000-8000-000000000044", "00000000-0000-4000-8000-000000000045"
	badRequest := "00000000-0000-4000-8000-000000000052"
	if err = client.WriteJSON(map[string]any{"type": "request", "requestId": badRequest, "sessionId": fixtureSession, "runtimeId": runtime, "command": map[string]any{"type": "promptWithConfiguration", "prompt": "must-not-run", "configuration": map[string]any{"provider": "devin", "options": map[string]any{"mode": "autoAcceptEdits"}}}}); err != nil {
		t.Fatal(err)
	}
	for {
		var item map[string]any
		if err = client.ReadJSON(&item); err != nil {
			t.Fatal(err)
		}
		if item["type"] == "response" && item["requestId"] == badRequest {
			outcome := item["outcome"].(map[string]any)
			detail, _ := outcome["error"].(map[string]any)
			if outcome["status"] != "error" || detail["code"] != "configurationRejected" {
				t.Fatalf("provider mismatch: %+v", item)
			}
			break
		}
	}
	checkDB, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	var rejectedCount int
	err = checkDB.QueryRow(`SELECT count(*) FROM messages WHERE session_id=? AND content=?`, fixtureSession, "must-not-run").Scan(&rejectedCount)
	_ = checkDB.Close()
	if err != nil || rejectedCount != 0 {
		t.Fatalf("rejected prompt was persisted: count=%d err=%v", rejectedCount, err)
	}
	observed := send(client, "00000000-0000-4000-8000-000000000046", runtime, map[string]any{"type": "promptWithConfiguration", "prompt": "callbacks", "turnId": turn, "messageId": message, "configuration": map[string]any{"provider": "codex", "options": map[string]any{"mode": "autoAcceptEdits", "model": "fixture-selected"}}})
	foundError := func(item map[string]any) bool {
		if item["type"] != "event" {
			return false
		}
		event, _ := item["event"].(map[string]any)
		return event["kind"] == "error" && event["payload"] == "provider tool is waiting for the unqualified product bridge"
	}
	seen := false
	for _, item := range observed {
		seen = seen || foundError(item)
	}
	for !seen {
		var item map[string]any
		if err := client.ReadJSON(&item); err != nil {
			t.Fatal(err)
		}
		seen = foundError(item)
	}
	received, err := os.ReadFile(filepath.Join(root, "received.jsonl"))
	if err != nil || !strings.Contains(string(received), `"model": "fixture-selected"`) {
		t.Fatalf("selected model did not reach provider: %v", err)
	}
	db, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	var savedStatus string
	var savedErrors int
	err = db.QueryRow(`SELECT status, (SELECT count(*) FROM messages WHERE session_id=? AND role='system' AND content=?) FROM sessions WHERE id=?`, fixtureSession, "provider tool is waiting for the unqualified product bridge", fixtureSession).Scan(&savedStatus, &savedErrors)
	_ = db.Close()
	if err != nil || savedStatus != "failed" || savedErrors != 1 {
		t.Fatalf("tool error checkpoint: status=%q messages=%d err=%v", savedStatus, savedErrors, err)
	}
	endpoint, err := runtimeipc.ReadEndpoint(hostRoot)
	if err != nil {
		t.Fatal(err)
	}
	_ = client.Close()
	if err = first.Process.Kill(); err != nil {
		t.Fatal(err)
	}
	_ = first.Wait()
	db, err = sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	if _, err = db.Exec(`CREATE TRIGGER fail_restored_error BEFORE INSERT ON messages WHEN NEW.role='system' BEGIN SELECT RAISE(ABORT, 'injected restored write failure'); END`); err != nil {
		t.Fatal(err)
	}
	_ = db.Close()
	_, client = connect()
	defer client.Close()
	const reattached = "00000000-0000-4000-8000-000000000047"
	failedID := "00000000-0000-4000-8000-000000000050"
	if err = client.WriteJSON(map[string]any{"type": "request", "requestId": failedID, "sessionId": fixtureSession, "runtimeId": reattached, "command": map[string]any{"type": "start", "options": options}}); err != nil {
		t.Fatal(err)
	}
	for {
		var item map[string]any
		if err = client.ReadJSON(&item); err != nil {
			t.Fatal(err)
		}
		if foundError(item) {
			t.Fatal("restored error was published before the failed checkpoint")
		}
		if item["type"] == "response" && item["requestId"] == failedID {
			outcome, ok := item["outcome"].(map[string]any)
			if !ok || outcome["status"] != "error" {
				t.Fatalf("failed restored checkpoint: %+v", item)
			}
			break
		}
	}
	db, err = sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	if _, err = db.Exec(`DROP TRIGGER fail_restored_error`); err != nil {
		t.Fatal(err)
	}
	_ = db.Close()
	restored := send(client, "00000000-0000-4000-8000-000000000048", reattached, map[string]any{"type": "start", "options": options})
	seen = false
	for _, item := range restored {
		seen = seen || foundError(item)
	}
	for !seen {
		var item map[string]any
		if err := client.ReadJSON(&item); err != nil {
			t.Fatal(err)
		}
		seen = foundError(item)
	}
	db, err = sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_busy_timeout=5000")
	if err != nil {
		t.Fatal(err)
	}
	err = db.QueryRow(`SELECT status, (SELECT count(*) FROM messages WHERE session_id=? AND role='system' AND content=?) FROM sessions WHERE id=?`, fixtureSession, "provider tool is waiting for the unqualified product bridge", fixtureSession).Scan(&savedStatus, &savedErrors)
	_ = db.Close()
	if err != nil || savedStatus != "failed" || savedErrors != 2 {
		t.Fatalf("restored tool error checkpoint: status=%q messages=%d err=%v", savedStatus, savedErrors, err)
	}
	after, err := runtimeipc.ReadEndpoint(hostRoot)
	if err != nil || after.Instance != endpoint.Instance || after.PID != endpoint.PID {
		t.Fatalf("host changed during reattachment: %+v %v", after, err)
	}
	send(client, "00000000-0000-4000-8000-000000000049", reattached, map[string]any{"type": "cancel"})
	deadline := time.Now().Add(5 * time.Second)
	for {
		received, err := os.ReadFile(filepath.Join(root, "received.jsonl"))
		if err == nil && strings.Contains(string(received), `"method": "turn/interrupt"`) {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("reattached cancellation did not reach the provider")
		}
		time.Sleep(20 * time.Millisecond)
	}
	starts, err := os.ReadFile(filepath.Join(root, "provider-starts.txt"))
	if err != nil || len(strings.Fields(string(starts))) != 1 {
		t.Fatalf("provider was not preserved across restart: %q %v", starts, err)
	}
}
