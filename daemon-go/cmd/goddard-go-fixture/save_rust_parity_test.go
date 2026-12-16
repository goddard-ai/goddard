package main

import (
	"bufio"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

func TestFixtureTaskStateSaveOverWebSocket(t *testing.T) {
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
				if err := cmd.Start(); err != nil {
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
			if err := ws.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": fixtureSession}); err != nil {
				t.Fatal(err)
			}
			var hello map[string]any
			if err := ws.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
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
			session := payload(send(10, map[string]any{"type": "hydrateSession", "sessionId": fixtureSession}))["session"].(map[string]any)
			session["title"] = "renamed"
			session["updated_at"] = 10
			session["messages"] = append(session["messages"].([]any), map[string]any{"id": "00000000-0000-4000-8000-000000000011", "role": "assistant", "content": "reply", "created_at": 4, "streaming": false})
			command := map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{session}}
			saved := payload(send(12, command))["sessions"].([]any)
			if len(saved) != 1 || saved[0].(map[string]any)["title"] != "renamed" || len(saved[0].(map[string]any)["messages"].([]any)) != 2 {
				t.Fatalf("save reply: %+v", saved)
			}
			payload(send(15, map[string]any{"type": "setTaskView", "detail": false, "generation": 1}))
			filtered := make(map[string]any, len(session))
			for key, value := range session {
				filtered[key] = value
			}
			filtered["title"] = "view update"
			filtered["updated_at"] = 11
			filtered["messages"] = session["messages"].([]any)[:1]
			viewSaved := payload(send(16, map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{filtered}}))["sessions"].([]any)
			if len(viewSaved) != 1 || viewSaved[0].(map[string]any)["title"] != "renamed" || len(viewSaved[0].(map[string]any)["messages"].([]any)) != 2 {
				t.Fatalf("filtered save: %+v", viewSaved)
			}
			bad := make(map[string]any, len(session))
			for key, value := range session {
				bad[key] = value
			}
			bad["title"] = "must not save"
			bad["status"] = nil
			badResult := send(13, map[string]any{"type": "saveTaskState", "projects": []any{}, "liveSessionIds": []any{}, "sessions": []any{bad}})
			if badResult["status"] != "error" {
				t.Fatalf("invalid save accepted: %+v", badResult)
			}
			hydrated := payload(send(14, map[string]any{"type": "hydrateSession", "sessionId": fixtureSession}))["session"].(map[string]any)
			messages := hydrated["messages"].([]any)
			if hydrated["title"] != "renamed" || len(messages) != 2 || messages[1].(map[string]any)["content"] != "reply" {
				t.Fatalf("hydrated save: %+v", hydrated)
			}
		})
	}
}
