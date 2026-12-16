package main

import (
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

func TestFixtureIntegrationProviderUpdatesMatchRust(t *testing.T) {
	results := map[string][]any{}

	for _, kind := range []string{"go", "rust"} {
		t.Run(kind, func(t *testing.T) {
			root, migrations := prepareFixture(t)
			initial := `{"integrations":[{"id":"linear","variantId":"read","providers":["openCode2"]},{"id":"github","variantId":"write","auth":"connected"},{"id":"synthetic-three","variantId":"none","auth":"ready"}],"mcp_servers":[{"id":"synthetic-stdio","transport":"stdio","command":"fixture-command","args":["hello"],"env":{"EXAMPLE":"synthetic"},"providers":["openCode2"]},{"id":"synthetic-http","name":"Remote","transport":"http","url":"https://example.invalid/mcp","headers":{"Authorization":"synthetic"}}]}`
			if err := os.WriteFile(filepath.Join(root, "settings.json"), []byte(initial), 0600); err != nil {
				t.Fatal(err)
			}

			var cmd *exec.Cmd
			if kind == "go" {
				args := []string{"--fixture-dir", root, "--migration-dir", migrations, "--default-cwd", root, "--partial-settings", "--integration-proxy", "--integration-json-provider-files"}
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
			if err := peer.WriteJSON(map[string]any{"type": "request", "requestId": barrierID, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": map[string]any{"type": "getSettings"}}); err != nil {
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

			receive := func(expected []any) {
				t.Helper()
				var event map[string]any
				if peer.ReadJSON(&event) != nil || event["type"] != "settingsChanged" {
					t.Fatal("settings notification missing")
				}
				settings, ok := event["settings"].(map[string]any)
				if !ok {
					t.Fatal("settings missing")
				}
				items, ok := settings["integrations"].([]any)
				if !ok {
					t.Fatal("integrations missing")
				}
				for _, v := range items {
					item, ok := v.(map[string]any)
					if ok && item["id"] == "github" {
						got, exists := item["providers"]
						if !exists {
							got = []any{}
						}
						if !reflect.DeepEqual(got, expected) {
							t.Fatal("provider notification differed")
						}
						return
					}
				}
				t.Fatal("configured integration missing")
			}
			one := send(1, map[string]any{"type": "setIntegrationProviders", "id": "github", "providers": []any{"claude", "amp"}})
			if one["status"] != "ok" {
				t.Fatal("provider update rejected")
			}
			receive([]any{"claude", "amp"})
			two := send(2, map[string]any{"type": "setIntegrationProviders", "id": "github", "providers": []any{}})
			if two["status"] != "ok" {
				t.Fatal("provider removal rejected")
			}
			receive([]any{})
			missing := send(3, map[string]any{"type": "setIntegrationProviders", "id": "missing", "providers": []any{"cursor"}})
			if missing["status"] != "ok" {
				t.Fatal("missing integration did not acknowledge")
			}
			receive([]any{})
			listed := send(4, map[string]any{"type": "listIntegrations"})
			body, ok := listed["payload"].(map[string]any)
			if !ok {
				t.Fatal("catalog missing")
			}
			results[kind] = []any{one, two, missing, body["snapshots"]}
		})
	}
	if results["go"] != nil && results["rust"] != nil && !reflect.DeepEqual(results["go"], results["rust"]) {
		t.Fatal("provider updates differ from Rust")
	}
}
