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

func TestFixtureCustomCommandsMatchRustOverWebSocket(t *testing.T) {
	results := map[string][][]any{}
	for _, kind := range []string{"go", "rust"} {
		t.Run(kind, func(t *testing.T) {
			root, migrations := prepareFixture(t)
			var cmd *exec.Cmd
			if kind == "go" {
				args := []string{"--fixture-dir", root, "--migration-dir", migrations, "--default-cwd", root, "--partial-settings"}
				if binary := os.Getenv("GODDARD_GO_FIXTURE_BINARY"); binary != "" {
					cmd = exec.Command(binary, args...)
				} else {
					cmd = exec.Command(os.Args[0], append([]string{"-test.run=^TestFixtureHelperProcess$", "--"}, args...)...)
				}
				cmd.Env = append(os.Environ(), "GODDARD_FIXTURE_TEST_CHILD=1", "GODDARD_DAEMON_TOKEN=fixture-secret")
			} else {
				binary := os.Getenv("GODDARD_COMPAT_DAEMON")
				if binary == "" {
					t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon")
				}
				cmd = exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
				cmd.Env = []string{"HOME=" + root, "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=fixture-secret", "PATH=" + os.Getenv("PATH")}
			}
			stdout, err := cmd.StdoutPipe()
			if err != nil {
				t.Fatal(err)
			}
			if err = cmd.Start(); err != nil {
				t.Fatal(err)
			}
			t.Cleanup(func() { _ = cmd.Process.Kill(); _ = cmd.Wait() })
			address := awaitCommandFixtureAddress(t, stdout)
			connect := func(id string) *websocket.Conn {
				t.Helper()
				ws, _, err := websocket.DefaultDialer.Dial("ws://"+address+"/v1", nil)
				if err != nil {
					t.Fatal(err)
				}
				t.Cleanup(func() { _ = ws.Close() })
				_ = ws.SetReadDeadline(time.Now().Add(15 * time.Second))
				if err = ws.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": id}); err != nil {
					t.Fatal(err)
				}
				var hello map[string]any
				if err = ws.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
					t.Fatal("hello failed")
				}
				return ws
			}
			source := connect("40000000-0000-4000-8000-000000000001")
			peer := connect("40000000-0000-4000-8000-000000000002")
			// Rust sends hello before registering its subscriber. A completed
			// request is the server's barrier for receiving later broadcasts.
			barrierID := "50000000-0000-4000-8000-000000000099"
			if err := peer.WriteJSON(map[string]any{"type": "request", "requestId": barrierID, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": map[string]any{"type": "listCustomCommands"}}); err != nil {
				t.Fatal(err)
			}
			var barrier map[string]any
			if err := peer.ReadJSON(&barrier); err != nil || barrier["type"] != "response" || barrier["requestId"] != barrierID {
				t.Fatal("peer subscription barrier failed")
			}
			send := func(n int, command map[string]any) map[string]any {
				t.Helper()
				id := fmt.Sprintf("50000000-0000-4000-8000-%012d", n)
				if err := source.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": command}); err != nil {
					t.Fatal(err)
				}
				var reply map[string]any
				if err := source.ReadJSON(&reply); err != nil {
					t.Fatal(err)
				}
				if reply["type"] != "response" || reply["requestId"] != id {
					t.Fatalf("source received unexpected message: %v", reply["type"])
				}
				outcome, ok := reply["outcome"].(map[string]any)
				if !ok {
					t.Fatal("missing outcome")
				}
				return outcome
			}
			payload := func(outcome map[string]any) []any {
				t.Helper()
				if outcome["status"] != "ok" {
					t.Fatalf("command failed: %v", outcome["status"])
				}
				body, ok := outcome["payload"].(map[string]any)
				if !ok || body["type"] != "customCommands" {
					t.Fatal("wrong payload")
				}
				list, ok := body["commands"].([]any)
				if !ok {
					t.Fatal("missing commands")
				}
				return list
			}
			receiveUpdate := func(want []any) {
				t.Helper()
				var event map[string]any
				if err := peer.ReadJSON(&event); err != nil {
					t.Fatal(err)
				}
				settings, ok := event["settings"].(map[string]any)
				if event["type"] != "settingsChanged" || !ok {
					t.Fatal("peer missed settings update")
				}
				got, exists := settings["custom_commands"]
				if !exists {
					got = []any{}
				}
				if !reflect.DeepEqual(got, want) {
					t.Fatal("peer received different custom commands")
				}
			}
			first := map[string]any{"id": "60000000-0000-4000-8000-000000000001", "name": "fixture", "script": "printf synthetic", "icon": "wrench"}
			one := payload(send(1, map[string]any{"type": "upsertCustomCommand", "command": first}))
			receiveUpdate(one)
			listed := payload(send(2, map[string]any{"type": "listCustomCommands"}))
			if !reflect.DeepEqual(one, listed) {
				t.Fatal("listing differs")
			}
			second := map[string]any{"id": "60000000-0000-4000-8000-000000000002", "name": "fixture", "script": "printf updated", "close_on_success": true}
			updated := payload(send(3, map[string]any{"type": "upsertCustomCommand", "command": second}))
			receiveUpdate(updated)
			removed := payload(send(4, map[string]any{"type": "removeCustomCommand", "name": " fixture "}))
			receiveUpdate(removed)
			if len(one) != 1 || len(updated) != 1 || len(removed) != 0 {
				t.Fatal("unexpected command counts")
			}
			if outcome := send(5, map[string]any{"type": "removeCustomCommand", "name": "missing"}); outcome["status"] != "error" {
				t.Fatal("missing command removal succeeded")
			}
			results[kind] = [][]any{one, updated, removed}
		})
	}
	if results["go"] != nil && results["rust"] != nil && !reflect.DeepEqual(results["go"], results["rust"]) {
		t.Fatal("Go and Rust custom command results differ")
	}
}

func awaitCommandFixtureAddress(t *testing.T, stdout io.Reader) string {
	t.Helper()
	ready := make(chan string, 1)
	go func() {
		var value struct {
			Address string `json:"address"`
		}
		_ = json.NewDecoder(bufio.NewReader(stdout)).Decode(&value)
		ready <- value.Address
	}()
	select {
	case addr := <-ready:
		if addr == "" {
			t.Fatal("daemon did not start")
		}
		return addr
	case <-time.After(15 * time.Second):
		t.Fatal("daemon readiness timed out")
	}
	return ""
}
