//go:build darwin || linux

package main

import (
	"context"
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
	send := func(client *websocket.Conn, requestID, runtimeID string, command map[string]any) {
		t.Helper()
		if err := client.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureSession, "runtimeId": runtimeID, "command": command}); err != nil {
			t.Fatal(err)
		}
		for {
			var item map[string]any
			if err := client.ReadJSON(&item); err != nil {
				t.Fatal(err)
			}
			if item["type"] == "response" && item["requestId"] == requestID {
				outcome, ok := item["outcome"].(map[string]any)
				if !ok || outcome["status"] != "ok" {
					t.Fatalf("command response: %+v", item)
				}
				return
			}
		}
	}
	options := map[string]any{"provider": "codex", "binary": codexBinary, "cwd": root, "mode": "autoAcceptEdits", "computerUseEnabled": false}
	first, client := connect()
	send(client, "00000000-0000-4000-8000-000000000043", runtime, map[string]any{"type": "start", "options": options})
	turn, message := "00000000-0000-4000-8000-000000000044", "00000000-0000-4000-8000-000000000045"
	send(client, "00000000-0000-4000-8000-000000000046", runtime, map[string]any{"type": "prompt", "prompt": "cancel", "turnId": turn, "messageId": message})
	for {
		var item map[string]any
		if err := client.ReadJSON(&item); err != nil {
			t.Fatal(err)
		}
		if item["type"] == "event" {
			event, _ := item["event"].(map[string]any)
			if event["kind"] == "textDelta" && event["payload"] == "waiting" {
				break
			}
		}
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
	_, client = connect()
	defer client.Close()
	const reattached = "00000000-0000-4000-8000-000000000047"
	send(client, "00000000-0000-4000-8000-000000000048", reattached, map[string]any{"type": "start", "options": options})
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
