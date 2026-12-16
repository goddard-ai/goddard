package main

import (
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/integrations"
)

func TestIntegrationCapabilityCacheMatchesRustStartup(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon")
	}
	root, _ := prepareFixture(t)
	cache := filepath.Join(root, "integration-http-capable-providers.json")
	if err := os.WriteFile(cache, []byte(`["cursor","claude","unknown"]`), 0600); err != nil {
		t.Fatal(err)
	}
	settings := []byte(`{"integrations_enabled":true,"integrations_proxy_token":"synthetic-master","mcp_servers":[{"id":"synthetic","transport":"http","url":"https://example.invalid","providers":["cursor","claude"]}]}`)
	if err := os.WriteFile(filepath.Join(root, "settings.json"), settings, 0600); err != nil {
		t.Fatal(err)
	}
	path, _, _ := integrations.ProviderJSONTarget(root, "cursor")
	if err := os.MkdirAll(filepath.Dir(path), 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte(`{"mcpServers":{"custom":{"command":"keep"},"goddard_old":{"command":"remove"}}}`), 0600); err != nil {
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
	capability := integrations.OpenCapabilities(cache)
	if !capability.Supports("cursor") || capability.Supports("claude") {
		t.Fatal("cache filtering differs")
	}
	cursor, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	var doc struct {
		Servers map[string]json.RawMessage `json:"mcpServers"`
	}
	if json.Unmarshal(cursor, &doc) != nil || len(doc.Servers) != 1 || doc.Servers["custom"] == nil {
		t.Fatal("Rust did not clear stale cursor entries")
	}
	entries, err := integrations.ProviderFileEntries(settings, "cursor", "127.0.0.1:1", "synthetic-master", capability.Supports("cursor"))
	if err != nil || len(entries) != 0 {
		t.Fatal("Go capability did not suppress file entries")
	}
	claude, _, _ := integrations.ProviderJSONTarget(root, "claude")
	if _, err := os.Stat(claude); err != nil {
		t.Fatal("Rust incorrectly treated non-ACP provider as capable")
	}
}
