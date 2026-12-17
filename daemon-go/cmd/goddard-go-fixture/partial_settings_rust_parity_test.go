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

func TestFixtureSettingsMatchRustOverWebSocket(t *testing.T) {
	catalogs := map[string]any{}
	autoPrompts := map[string]any{}

	for _, kind := range []string{"go", "rust"} {
		t.Run(kind, func(t *testing.T) {
			root, migrations := prepareFixture(t)
			desktopFiles := map[string]string{
				"app.json":   `{"theme":"dark","desktopOnly":"keep"}`,
				"state.json": `{"app_state_version":1,"desktopOnly":"keep"}`,
			}
			for name, content := range desktopFiles {
				if err := os.WriteFile(filepath.Join(root, name), []byte(content), 0600); err != nil {
					t.Fatal(err)
				}
			}
			initial := `{"integrations":[{"id":"linear","variantId":"read","providers":["openCode2"]},{"id":"github","variantId":"write","auth":"connected"},{"id":"synthetic-three","variantId":"none","auth":"ready"}],"mcp_servers":[{"id":"synthetic-stdio","transport":"stdio","command":"fixture-command","args":["hello"],"env":{"EXAMPLE":"synthetic"},"providers":["openCode2"]},{"id":"synthetic-http","name":"Remote","transport":"http","url":"https://example.invalid/mcp","headers":{"Authorization":"synthetic"}}]}`
			if err := os.WriteFile(filepath.Join(root, "settings.json"), []byte(initial), 0600); err != nil {
				t.Fatal(err)
			}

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
			catalogOutcome := send(8, map[string]any{"type": "listIntegrations"})
			catalogPayload, ok := catalogOutcome["payload"].(map[string]any)
			if catalogOutcome["status"] != "ok" || !ok || catalogPayload["type"] != "integrations" {
				t.Fatal("integration catalog unavailable")
			}
			catalogs[kind] = catalogPayload["snapshots"]
			settings := func(outcome map[string]any) map[string]any {
				t.Helper()
				body, ok := outcome["payload"].(map[string]any)
				if outcome["status"] != "ok" || !ok || body["type"] != "settings" {
					t.Fatal("get settings failed")
				}
				value, ok := body["settings"].(map[string]any)
				if !ok {
					t.Fatal("missing settings")
				}
				return value
			}
			if out := send(9, map[string]any{"type": "loadComposerDrafts"}); out["status"] != "ok" {
				t.Fatal("enabled composer drafts unavailable")
			}
			doc := settings(send(1, map[string]any{"type": "getSettings"}))
			rules, ok := doc["auto_prompts"].([]any)
			if !ok || len(rules) == 0 {
				t.Fatal("missing default automatic prompt rules")
			}
			firstRule, ok := rules[0].(map[string]any)
			if !ok || firstRule["enabled"] != false {
				t.Fatal("shipped automatic prompt rule must start disabled")
			}
			autoPrompts[kind] = rules
			expectedServers := []any{
				map[string]any{"id": "synthetic-stdio", "transport": "stdio", "command": "fixture-command", "args": []any{"hello"}, "env": map[string]any{"EXAMPLE": "synthetic"}, "providers": []any{"openCode"}},
				map[string]any{"id": "synthetic-http", "name": "Remote", "transport": "http", "url": "https://example.invalid/mcp", "headers": map[string]any{"Authorization": "synthetic"}},
			}
			expectedIntegrations := []any{
				map[string]any{"id": "linear", "variantId": "read", "providers": []any{"openCode"}, "auth": "needsAuth"},
				map[string]any{"id": "github", "variantId": "write", "auth": "connected"},
				map[string]any{"id": "synthetic-three", "variantId": "none", "auth": "ready"},
			}
			if !reflect.DeepEqual(doc["integrations"], expectedIntegrations) {
				t.Fatal("integration settings did not match Rust representation")
			}
			if !reflect.DeepEqual(doc["mcp_servers"], expectedServers) {
				t.Fatal("MCP settings did not match expected Rust representation")
			}

			doc["agent_settings_enabled"] = false
			doc["composer_drafts_experiment_enabled"] = false
			doc["qa_branch"] = "fixture-settings"
			doc["computer_use_allowed_apps"] = []any{
				map[string]any{"bundleId": "org.example.synthetic", "appName": "Fixture", "future": true},
				map[string]any{"bundleId": "org.example.verified", "appName": "Verified", "verified": true},
			}
			expectedGrants := []any{
				map[string]any{"bundleId": "org.example.synthetic", "appName": "Fixture", "verified": false},
				map[string]any{"bundleId": "org.example.verified", "appName": "Verified", "verified": true},
			}
			out := send(2, map[string]any{"type": "updateSettings", "settings": doc})
			body, ok := out["payload"].(map[string]any)
			if out["status"] != "ok" || !ok || body["type"] != "ack" {
				t.Fatal("update settings failed")
			}
			var event map[string]any
			if err := peer.ReadJSON(&event); err != nil {
				t.Fatal(err)
			}
			changed, ok := event["settings"].(map[string]any)
			if event["type"] != "settingsChanged" || !ok || changed["qa_branch"] != "fixture-settings" || changed["agent_settings_enabled"] != false || changed["composer_drafts_experiment_enabled"] != false {
				t.Fatal("incorrect settings notification")
			}
			if !reflect.DeepEqual(changed["computer_use_allowed_apps"], expectedGrants) {
				t.Fatal("notification changed computer app grants")
			}
			if out := send(4, map[string]any{"type": "loadComposerDrafts"}); out["status"] != "error" {
				t.Fatal("disabled composer drafts remained available")
			}
			current := settings(send(3, map[string]any{"type": "getSettings"}))
			if !reflect.DeepEqual(current["computer_use_allowed_apps"], expectedGrants) {
				t.Fatal("computer app grants did not survive settings update")
			}
			if current["qa_branch"] != "fixture-settings" || current["agent_settings_enabled"] != false || current["composer_drafts_experiment_enabled"] != false {
				t.Fatal("settings did not persist")
			}
			current["auto_prompts"] = []any{}
			if out := send(5, map[string]any{"type": "updateSettings", "settings": current}); out["status"] != "ok" {
				t.Fatal("empty automatic prompt rules rejected")
			}
			if err := peer.ReadJSON(&event); err != nil || event["type"] != "settingsChanged" {
				t.Fatal("automatic prompt settings notification missing")
			}
			rules, ok = settings(send(6, map[string]any{"type": "getSettings"}))["auto_prompts"].([]any)
			if !ok || len(rules) != 0 {
				t.Fatal("explicitly empty automatic prompt rules were not preserved")
			}
			if err := cmd.Process.Kill(); err != nil {
				t.Fatal(err)
			}
			_ = cmd.Wait()
			restart := exec.Command(cmd.Path, cmd.Args[1:]...)
			restart.Env = cmd.Env
			restartOutput, err := restart.StdoutPipe()
			if err != nil {
				t.Fatal(err)
			}
			if err = restart.Start(); err != nil {
				t.Fatal(err)
			}
			t.Cleanup(func() { _ = restart.Process.Kill(); _ = restart.Wait() })
			address = awaitCommandFixtureAddress(t, restartOutput)
			source = connect("40000000-0000-4000-8000-000000000003")
			rules, ok = settings(send(7, map[string]any{"type": "getSettings"}))["auto_prompts"].([]any)
			if !ok || len(rules) != 0 {
				t.Fatal("empty automatic prompt rules did not survive restart")
			}
			for name, expected := range desktopFiles {
				actual, err := os.ReadFile(filepath.Join(root, name))
				if err != nil || string(actual) != expected {
					t.Fatalf("daemon changed desktop-owned %s: %v", name, err)
				}
			}
		})
	}
	if catalogs["go"] != nil && catalogs["rust"] != nil && !reflect.DeepEqual(catalogs["go"], catalogs["rust"]) {
		t.Fatal("integration catalog differs from Rust")
	}
	if autoPrompts["go"] != nil && autoPrompts["rust"] != nil && !reflect.DeepEqual(autoPrompts["go"], autoPrompts["rust"]) {
		t.Fatal("automatic prompt defaults differ from Rust")
	}
}
