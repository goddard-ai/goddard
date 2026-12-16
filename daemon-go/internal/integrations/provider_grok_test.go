package integrations

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"

	"github.com/pelletier/go-toml/v2"
)

func TestGrokConfigPreservesUnmanagedAndRefusesInvalid(t *testing.T) {
	path := filepath.Join(t.TempDir(), "config.toml")
	initial := []byte("model = 'test'\n[mcp_servers.manual]\ncommand = 'manual'\n[mcp_servers.goddard_old]\nurl = 'old'\n")
	if err := os.WriteFile(path, initial, 0600); err != nil {
		t.Fatal(err)
	}
	entries := map[string]json.RawMessage{"goddard_new": json.RawMessage(`{"url":"http://127.0.0.1:123/mcp/new","headers":{"Authorization":"Bearer synthetic"}}`)}
	if err := SyncGrokProviderConfig(path, entries); err != nil {
		t.Fatal(err)
	}
	raw, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	var doc map[string]any
	if err := toml.Unmarshal(raw, &doc); err != nil {
		t.Fatal(err)
	}
	servers := doc["mcp_servers"].(map[string]any)
	managed := servers["goddard_new"].(map[string]any)
	headers := managed["http_headers"].(map[string]any)
	if doc["model"] != "test" || servers["manual"].(map[string]any)["command"] != "manual" || servers["goddard_old"] != nil || managed["enabled"] != true || headers["Authorization"] != "Bearer synthetic" {
		t.Fatal("incorrect managed or unmanaged Grok configuration")
	}
	if err := SyncGrokProviderConfig(path, nil); err != nil {
		t.Fatal(err)
	}
	raw, _ = os.ReadFile(path)
	doc = nil
	if err := toml.Unmarshal(raw, &doc); err != nil {
		t.Fatal(err)
	}
	servers = doc["mcp_servers"].(map[string]any)
	if _, ok := servers["goddard_new"]; ok || servers["manual"] == nil {
		t.Fatal("managed removal changed unrelated servers")
	}
	invalid := []byte("[mcp_servers\ncredential = 'synthetic'\n")
	if err := os.WriteFile(path, invalid, 0600); err != nil {
		t.Fatal(err)
	}
	if err := SyncGrokProviderConfig(path, entries); err == nil {
		t.Fatal("invalid TOML accepted")
	}
	after, _ := os.ReadFile(path)
	if string(after) != string(invalid) {
		t.Fatal("invalid configuration was overwritten")
	}
}
