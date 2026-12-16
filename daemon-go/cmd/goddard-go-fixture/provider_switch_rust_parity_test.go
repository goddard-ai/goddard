package main

import (
	"bufio"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	"reflect"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

func TestFixtureProviderSwitchOverWebSocket(t *testing.T) {
	results := make(map[string]map[string]any)
	for _, kind := range []string{"go", "rust"} {
		t.Run(kind, func(t *testing.T) {
			root, migrations := prepareFixture(t)
			var stdout io.ReadCloser
			if kind == "go" {
				_, stdout = startFixture(t, root, migrations)
			} else {
				binary := os.Getenv("GODDARD_COMPAT_DAEMON")
				if binary == "" {
					t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon")
				}
				cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
				cmd.Env = []string{"HOME=" + root, "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=fixture-secret", "PATH=" + os.Getenv("PATH")}
				var err error
				stdout, err = cmd.StdoutPipe()
				if err != nil {
					t.Fatal(err)
				}
				if err = cmd.Start(); err != nil {
					t.Fatal(err)
				}
				t.Cleanup(func() { _ = cmd.Process.Kill(); _ = cmd.Wait() })
			}
			ready := make(chan string, 1)
			go func() {
				var row struct {
					Address string `json:"address"`
				}
				_ = json.NewDecoder(bufio.NewReader(stdout)).Decode(&row)
				ready <- row.Address
			}()
			var address string
			select {
			case address = <-ready:
			case <-time.After(15 * time.Second):
				t.Fatal("readiness timed out")
			}
			if address == "" {
				t.Fatal("daemon did not start")
			}
			ws, _, err := websocket.DefaultDialer.Dial("ws://"+address+"/v1", nil)
			if err != nil {
				t.Fatal(err)
			}
			defer ws.Close()
			_ = ws.SetReadDeadline(time.Now().Add(15 * time.Second))
			if err = ws.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": fixtureSession}); err != nil {
				t.Fatal(err)
			}
			var hello map[string]any
			if err = ws.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
				t.Fatalf("hello: %v %v", hello, err)
			}
			send := func(n int, command map[string]any) map[string]any {
				t.Helper()
				id := fmt.Sprintf("00000000-0000-4000-8000-%012d", n)
				if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": command}); err != nil {
					t.Fatal(err)
				}
				for {
					var response map[string]any
					if err := ws.ReadJSON(&response); err != nil {
						t.Fatal(err)
					}
					if response["type"] == "response" && response["requestId"] == id {
						return response["outcome"].(map[string]any)
					}
				}
			}
			payload := func(outcome map[string]any) map[string]any {
				t.Helper()
				if outcome["status"] != "ok" {
					t.Fatalf("request: %+v", outcome)
				}
				return outcome["payload"].(map[string]any)
			}
			hydrated := payload(send(61, map[string]any{"type": "hydrateSession", "sessionId": fixtureSession}))["session"].(map[string]any)
			history := hydrated["history_generation"]
			if history == nil {
				history = 0
			}
			boundary := map[string]any{"messages": len(hydrated["messages"].([]any)), "blocks": len(hydrated["transcript_blocks"].([]any))}
			switchRequest := map[string]any{"source": hydrated["provider"], "historyGeneration": history, "boundary": boundary, "configuration": map[string]any{"provider": "claude", "options": map[string]any{"mode": "ask", "model": "model-selected"}}, "handoff": "previous conversation"}
			bad := make(map[string]any, len(switchRequest))
			for key, value := range switchRequest {
				bad[key] = value
			}
			bad["boundary"] = map[string]any{"messages": 99, "blocks": 0}
			if outcome := send(62, map[string]any{"type": "switchSessionProvider", "request": bad}); outcome["status"] != "error" {
				t.Fatalf("stale handoff accepted: %+v", outcome)
			}
			reply := payload(send(63, map[string]any{"type": "switchSessionProvider", "request": switchRequest}))["session"].(map[string]any)
			messages := reply["messages"].([]any)
			if reply["provider"] != "claude" || reply["model"] != "model-selected" || reply["pending_provider_context"] != "previous conversation" || len(messages) != 1 {
				t.Fatalf("switch reply: %+v", reply)
			}
			notice := messages[0].(map[string]any)
			if notice["content"] != "Switched provider — Codex CLI → Claude Code" || notice["notice"].(map[string]any)["type"] != "providerSwitched" {
				t.Fatalf("switch notice: %+v", notice)
			}
			delete(reply, "updated_at")
			delete(notice, "id")
			delete(notice, "created_at")
			results[kind] = reply
			reloaded := payload(send(64, map[string]any{"type": "hydrateSession", "sessionId": fixtureSession}))["session"].(map[string]any)
			if reloaded["provider"] != "claude" || reloaded["pending_provider_context"] != "previous conversation" || len(reloaded["messages"].([]any)) != int(boundary["messages"].(int))+1 {
				t.Fatalf("reloaded switch: %+v", reloaded)
			}
		})
	}
	if results["go"] != nil && results["rust"] != nil && !reflect.DeepEqual(results["go"], results["rust"]) {
		goJSON, _ := json.Marshal(results["go"])
		rustJSON, _ := json.Marshal(results["rust"])
		t.Fatalf("switch reply differs:\nGo: %s\nRust: %s", goJSON, rustJSON)
	}
}
