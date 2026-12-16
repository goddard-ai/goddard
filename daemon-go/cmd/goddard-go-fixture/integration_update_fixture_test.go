package main

import (
	"bufio"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

func TestFixtureIntegrationUpdatePublishesAfterProviderSync(t *testing.T) {
	upstream := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Authorization") != "Bearer synthetic-upstream" {
			t.Error("upstream authorization differs")
		}
		_, _ = io.WriteString(w, "fixture")
	}))
	defer upstream.Close()
	root, migrations := prepareFixture(t)
	if err := os.WriteFile(filepath.Join(root, "settings.json"), []byte(`{"integrations":[{"id":"github","variantId":"default","auth":"needsAuth"}]}`), 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(filepath.Join(root, "secrets"), 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(root, "secrets", "github.secret"), []byte(`{"kind":"apiKey","key":"synthetic-key"}`), 0600); err != nil {
		t.Fatal(err)
	}

	args := []string{"--fixture-dir", root, "--migration-dir", migrations, "--default-cwd", root, "--partial-settings", "--integration-proxy", "--integration-json-provider-files"}
	var cmd *exec.Cmd
	if binary := os.Getenv("GODDARD_GO_FIXTURE_BINARY"); binary != "" {
		cmd = exec.Command(binary, args...)
	} else {
		cmd = exec.Command(os.Args[0], append([]string{"-test.run=^TestIntegrationProxyHelperProcess$", "--"}, args...)...)
	}
	cmd.Env = append(os.Environ(), "GODDARD_FIXTURE_TEST_CHILD=1", "GODDARD_DAEMON_TOKEN=fixture-secret")
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = cmd.Process.Kill(); _ = cmd.Wait() })
	var ready struct {
		Address string `json:"address"`
		Proxy   string `json:"integrationProxyAddress"`
		Home    string `json:"integrationProviderHome"`
	}
	if json.NewDecoder(bufio.NewReader(stdout)).Decode(&ready) != nil || ready.Home == "" {
		t.Fatal("fixture not ready")
	}
	connect := func(id string) *websocket.Conn {
		t.Helper()
		ws, _, err := websocket.DefaultDialer.Dial("ws://"+ready.Address+"/v1", nil)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { _ = ws.Close() })
		_ = ws.SetReadDeadline(time.Now().Add(10 * time.Second))
		if err = ws.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-secret", "clientId": id}); err != nil {
			t.Fatal(err)
		}
		var hello map[string]any
		if ws.ReadJSON(&hello) != nil || hello["type"] != "hello" {
			t.Fatal("hello failed")
		}
		return ws
	}
	source := connect("40000000-0000-4000-8000-000000000011")
	peer := connect("40000000-0000-4000-8000-000000000012")
	send := func(ws *websocket.Conn, n int, command map[string]any) map[string]any {
		t.Helper()
		id := fmt.Sprintf("50000000-0000-4000-8000-%012d", n)
		if ws.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": fixtureSession, "runtimeId": fixtureSession, "command": command}) != nil {
			t.Fatal("request failed")
		}
		var reply map[string]any
		if ws.ReadJSON(&reply) != nil || reply["type"] != "response" || reply["requestId"] != id {
			t.Fatal("unexpected response")
		}
		out, ok := reply["outcome"].(map[string]any)
		if !ok {
			t.Fatal("missing outcome")
		}
		return out
	}
	_ = send(peer, 99, map[string]any{"type": "getSettings"})
	out := send(source, 1, map[string]any{"type": "getSettings"})
	payload, ok := out["payload"].(map[string]any)
	if !ok {
		t.Fatal("settings missing")
	}
	doc, ok := payload["settings"].(map[string]any)
	if !ok {
		t.Fatal("settings missing")
	}
	token, ok := doc["integrations_proxy_token"].(string)
	if !ok || token == "" {
		t.Fatal("token missing")
	}
	doc["mcp_servers"] = []any{map[string]any{"id": "new", "transport": "http", "url": upstream.URL, "headers": map[string]string{"Authorization": "Bearer synthetic-upstream"}, "providers": []string{"claude"}}}
	if send(source, 2, map[string]any{"type": "updateSettings", "settings": doc})["status"] != "ok" {
		t.Fatal("update rejected")
	}
	var event map[string]any
	if peer.ReadJSON(&event) != nil || event["type"] != "settingsChanged" {
		t.Fatal("peer notification missing")
	}
	path := filepath.Join(ready.Home, ".claude.json")
	file, err := os.ReadFile(path)
	if err != nil {
		t.Fatal("provider config missing after notification")
	}
	var config struct {
		Servers map[string]struct {
			URL     string            `json:"url"`
			Headers map[string]string `json:"headers"`
		} `json:"mcpServers"`
	}
	if json.Unmarshal(file, &config) != nil || config.Servers["goddard_new"].URL != fmt.Sprintf("http://%s/mcp/new", ready.Proxy) || config.Servers["goddard_new"].Headers["Authorization"] != "Bearer "+token || strings.Contains(string(file), "synthetic-upstream") {
		t.Fatal("provider config not synchronized")
	}
	request := func() int {
		t.Helper()
		req, _ := http.NewRequest("POST", fmt.Sprintf("http://%s/mcp/new", ready.Proxy), nil)
		req.Header.Set("Authorization", "Bearer "+token)
		client := &http.Client{Timeout: 5 * time.Second}
		response, err := client.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		_ = response.Body.Close()
		return response.StatusCode
	}
	if request() != 200 {
		t.Fatal("new proxy endpoint unavailable")
	}
	doc["mcp_servers"] = []any{}
	if send(source, 3, map[string]any{"type": "updateSettings", "settings": doc})["status"] != "ok" {
		t.Fatal("removal rejected")
	}
	event = nil
	if peer.ReadJSON(&event) != nil || event["type"] != "settingsChanged" {
		t.Fatal("removal notification missing")
	}
	file, err = os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	var after struct {
		Servers map[string]json.RawMessage `json:"mcpServers"`
	}
	if json.Unmarshal(file, &after) != nil || len(after.Servers) != 0 || request() != 404 {
		t.Fatal("removed server remained available")
	}
	doc["mcp_servers"] = []any{map[string]any{"id": "unsupported", "transport": "stdio", "command": "synthetic", "providers": []string{"cursor"}}}
	if send(source, 4, map[string]any{"type": "updateSettings", "settings": doc})["status"] != "error" {
		t.Fatal("unsupported ACP update accepted")
	}
	if send(source, 5, map[string]any{"type": "setIntegrationProviders", "id": "github", "providers": []any{"claude"}})["status"] != "ok" {
		t.Fatal("catalog provider update rejected")
	}
	event = nil
	if peer.ReadJSON(&event) != nil || event["type"] != "settingsChanged" {
		t.Fatal("provider update notification missing")
	}
	file, err = os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	after = struct {
		Servers map[string]json.RawMessage `json:"mcpServers"`
	}{}
	if json.Unmarshal(file, &after) != nil || after.Servers["goddard_github"] == nil {
		t.Fatal("provider file not synchronized before notification")
	}
	if send(source, 6, map[string]any{"type": "setIntegrationProviders", "id": "github", "providers": []any{"devin"}})["status"] != "error" {
		t.Fatal("unsupported provider accepted")
	}
	if send(source, 7, map[string]any{"type": "disconnectIntegration", "id": "github"})["status"] != "ok" {
		t.Fatal("disconnect rejected")
	}
	event = nil
	if peer.ReadJSON(&event) != nil || event["type"] != "settingsChanged" {
		t.Fatal("disconnect notification missing")
	}
	if _, err := os.Stat(filepath.Join(root, "secrets", "github.secret")); !os.IsNotExist(err) {
		t.Fatal("fixture credential survived disconnect")
	}
	file, err = os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	after = struct {
		Servers map[string]json.RawMessage `json:"mcpServers"`
	}{}
	if json.Unmarshal(file, &after) != nil || after.Servers["goddard_github"] != nil {
		t.Fatal("provider file survived disconnect")
	}
	if send(source, 8, map[string]any{"type": "connectIntegration", "id": "github", "variantId": "missing", "providers": []any{"claude"}, "apiKey": "  synthetic-new-key  "})["status"] != "ok" {
		t.Fatal("API key connect rejected")
	}
	event = nil
	if peer.ReadJSON(&event) != nil || event["type"] != "settingsChanged" {
		t.Fatal("connect notification missing")
	}
	rawEvent, err := json.Marshal(event)
	if err != nil || strings.Contains(string(rawEvent), "synthetic-new-key") {
		t.Fatal("connect leaked key to peer")
	}
	stored, err := os.ReadFile(filepath.Join(root, "secrets", "github.secret"))
	if err != nil {
		t.Fatal("credential not stored")
	}
	var credential struct {
		Kind string `json:"kind"`
		Key  string `json:"key"`
	}
	if json.Unmarshal(stored, &credential) != nil || credential.Kind != "apiKey" || credential.Key != "  synthetic-new-key  " {
		t.Fatal("credential did not preserve key")
	}
	file, err = os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	after = struct {
		Servers map[string]json.RawMessage `json:"mcpServers"`
	}{}
	if json.Unmarshal(file, &after) != nil || after.Servers["goddard_github"] == nil || strings.Contains(string(file), "synthetic-new-key") {
		t.Fatal("connected provider config invalid")
	}
	catalog := send(source, 9, map[string]any{"type": "listIntegrations"})
	body, ok := catalog["payload"].(map[string]any)
	if !ok {
		t.Fatal("catalog missing")
	}
	items, ok := body["snapshots"].([]any)
	if !ok {
		t.Fatal("catalog missing")
	}
	found := false
	for _, raw := range items {
		item, ok := raw.(map[string]any)
		if ok && item["id"] == "github" {
			configured, ok := item["configured"].(map[string]any)
			found = ok && configured["variantId"] == "default" && configured["auth"] == "connected"
		}
	}
	if !found {
		t.Fatal("connected integration not reported")
	}
	if send(source, 10, map[string]any{"type": "connectIntegration", "id": "linear", "variantId": "read-only", "providers": []any{"claude"}})["status"] != "error" {
		t.Fatal("unimplemented browser auth accepted")
	}

}
