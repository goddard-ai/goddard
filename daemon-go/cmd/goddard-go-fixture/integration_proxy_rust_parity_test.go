package main

import (
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/integrations"
)

func TestIntegrationProxyMatchesRust(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon")
	}
	var upstreamRequests = make(chan map[string]string, 4)
	upstream := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		upstreamRequests <- map[string]string{"method": r.Method, "body": string(body), "authorization": r.Header.Get("Authorization"), "test": r.Header.Get("X-Fixture")}
		w.Header().Set("Content-Type", "text/event-stream")
		_, _ = io.WriteString(w, "data: synthetic\n\n")
		w.(http.Flusher).Flush()
	}))
	defer upstream.Close()
	root, _ := prepareFixture(t)
	initialProvider := []byte(`{"other":{"keep":true},"mcpServers":{"custom":{"command":"keep"},"goddard_old":{"command":"old"}}}`)
	if err := os.WriteFile(filepath.Join(root, ".claude.json"), initialProvider, 0600); err != nil {
		t.Fatal(err)
	}

	providers := []string{"claude", "cursor", "kimi", "fx", "antigravity", "muse", "amp"}
	config := map[string]any{"integrations_enabled": true, "integrations_proxy_token": "synthetic-master", "integrations": []any{map[string]any{"id": "catalog-synthetic", "variantId": "default", "providers": providers}}, "mcp_servers": []any{map[string]any{"id": "synthetic", "transport": "http", "url": upstream.URL, "headers": map[string]string{"Authorization": "Bearer synthetic-upstream"}, "providers": providers}, map[string]any{"id": "stdio-synthetic", "transport": "stdio", "command": "fixture-command", "args": []string{"hello"}, "env": map[string]string{"EXAMPLE": "synthetic"}, "providers": providers}}}
	data, err := json.Marshal(config)
	if err != nil {
		t.Fatal(err)
	}
	if err = os.WriteFile(filepath.Join(root, "settings.json"), data, 0600); err != nil {
		t.Fatal(err)
	}
	cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
	cmd.Env = []string{"HOME=" + root, "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=fixture-secret", "PATH=" + os.Getenv("PATH")}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = cmd.Process.Kill(); _ = cmd.Wait() })
	_ = awaitCommandFixtureAddress(t, stdout)
	var provider struct {
		Servers map[string]struct {
			URL string `json:"url"`
		} `json:"mcpServers"`
	}
	file, err := os.ReadFile(filepath.Join(root, ".claude.json"))
	if err != nil {
		t.Fatal("isolated provider config missing")
	}
	if json.Unmarshal(file, &provider) != nil {
		t.Fatal("invalid isolated provider config")
	}
	endpoint := provider.Servers["goddard_synthetic"].URL
	parsed, err := url.Parse(endpoint)
	if err != nil || parsed.Hostname() != "127.0.0.1" || parsed.Path != "/mcp/synthetic" {
		t.Fatal("unexpected proxy endpoint")
	}
	for _, name := range providers {
		path, keys, ok := integrations.ProviderJSONTarget(root, name)
		if !ok {
			t.Fatal("provider target missing")
		}
		rustFile, err := os.ReadFile(path)
		if err != nil {
			t.Fatalf("Rust config missing for %s", name)
		}
		var rustDocument map[string]any
		if json.Unmarshal(rustFile, &rustDocument) != nil {
			t.Fatal("invalid Rust provider config")
		}
		node := rustDocument
		for _, key := range keys {
			var ok bool
			node, ok = node[key].(map[string]any)
			if !ok {
				t.Fatal("Rust provider section missing")
			}
		}
		entries, err := integrations.ProviderFileEntries(data, name, parsed.Host, "synthetic-master", false)
		if err != nil {
			t.Fatal(err)
		}
		var expected map[string]any
		encoded, err := json.Marshal(entries)
		if err != nil || json.Unmarshal(encoded, &expected) != nil {
			t.Fatal("invalid Go entries")
		}
		if name == "claude" {
			delete(node, "custom")
		}
		if !reflect.DeepEqual(node, expected) {
			t.Fatalf("Rust and Go integration entries differ for %s", name)
		}
	}
	goProviderPath := filepath.Join(root, "synthetic-go-provider.json")
	if err := os.WriteFile(goProviderPath, initialProvider, 0600); err != nil {
		t.Fatal(err)
	}
	goEntries, err := integrations.ProviderFileEntries(data, "claude", parsed.Host, "synthetic-master", false)
	if err != nil {
		t.Fatal(err)
	}
	if err := integrations.SyncJSONProviderConfig(goProviderPath, []string{"mcpServers"}, goEntries); err != nil {
		t.Fatal(err)
	}
	goFile, err := os.ReadFile(goProviderPath)
	if err != nil {
		t.Fatal(err)
	}
	var rustJSON, goJSON any
	if json.Unmarshal(file, &rustJSON) != nil || json.Unmarshal(goFile, &goJSON) != nil || !reflect.DeepEqual(rustJSON, goJSON) {
		t.Fatal("Rust and Go provider config merges differ")
	}
	goProxy, err := integrations.NewProxy("synthetic-master", integrations.SettingsResolver(func() []byte { return data }, nil))
	if err != nil {
		t.Fatal(err)
	}
	goServer := httptest.NewServer(goProxy)
	defer goServer.Close()
	rustBase := "http://" + parsed.Host
	type result struct {
		status      int
		body        string
		contentType string
	}
	send := func(base, path, token string) result {
		t.Helper()
		req, err := http.NewRequest("POST", base+path, strings.NewReader("synthetic payload"))
		if err != nil {
			t.Fatal(err)
		}
		if token != "" {
			req.Header.Set("Authorization", "Bearer "+token)
		}
		req.Header.Set("X-Fixture", "synthetic")
		client := &http.Client{Timeout: 10 * time.Second}
		resp, err := client.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		defer resp.Body.Close()
		raw, err := io.ReadAll(resp.Body)
		if err != nil {
			t.Fatal(err)
		}
		body := string(raw)
		if resp.StatusCode >= 400 {
			var obj map[string]any
			if json.Unmarshal(raw, &obj) != nil {
				t.Fatal("invalid error body")
			}
			normalized, _ := json.Marshal(obj)
			body = string(normalized)
		}
		return result{resp.StatusCode, body, resp.Header.Get("Content-Type")}
	}
	for _, tc := range []struct{ path, token string }{{"/mcp/synthetic", "wrong"}, {"/mcp/missing", "synthetic-master"}, {"/wrong", "synthetic-master"}, {"/mcp/synthetic?query=1", "synthetic-master"}, {"/mcp/synthetic", "synthetic-master"}, {"/mcp/synthetic/", "synthetic-master"}} {
		rust := send(rustBase, tc.path, tc.token)
		goResult := send(goServer.URL, tc.path, tc.token)
		if !reflect.DeepEqual(rust, goResult) {
			t.Fatalf("proxy results differ for %s: Rust status %d, Go status %d", tc.path, rust.status, goResult.status)
		}
	}
	for i := 0; i < 4; i++ {
		select {
		case got := <-upstreamRequests:
			want := map[string]string{"method": "POST", "body": "synthetic payload", "authorization": "Bearer synthetic-upstream", "test": "synthetic"}
			if !reflect.DeepEqual(got, want) {
				t.Fatal("upstream request differed")
			}
		case <-time.After(5 * time.Second):
			t.Fatal("upstream request missing")
		}
	}
	select {
	case <-upstreamRequests:
		t.Fatal("denied request reached upstream")
	default:
	}
}
