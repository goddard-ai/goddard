package integrations

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
)

func TestProviderConfigPreservesUnmanagedAndRejectsInvalid(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "nested", "config.json")
	if err := SyncJSONProviderConfig(path, []string{"amp", "mcpServers"}, nil); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatal("created unneeded configuration")
	}
	if err := os.MkdirAll(filepath.Dir(path), 0700); err != nil {
		t.Fatal(err)
	}
	original := []byte(`{"other":{"keep":1},"amp":{"keep":true,"mcpServers":{"custom":{"command":"keep"},"goddard_old":{"secret":"synthetic"}}}}`)
	if err := os.WriteFile(path, original, 0600); err != nil {
		t.Fatal(err)
	}
	entries := map[string]json.RawMessage{"goddard_new": json.RawMessage(`{"url":"http://127.0.0.1:1/mcp/new"}`)}
	if err := SyncJSONProviderConfig(path, []string{"amp", "mcpServers"}, entries); err != nil {
		t.Fatal(err)
	}
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	var parsed struct {
		Other map[string]int `json:"other"`
		Amp   struct {
			Keep    bool                       `json:"keep"`
			Servers map[string]json.RawMessage `json:"mcpServers"`
		} `json:"amp"`
	}
	if json.Unmarshal(data, &parsed) != nil || parsed.Other["keep"] != 1 || !parsed.Amp.Keep || parsed.Amp.Servers["custom"] == nil || parsed.Amp.Servers["goddard_new"] == nil || parsed.Amp.Servers["goddard_old"] != nil {
		t.Fatal("managed merge changed unrelated configuration")
	}
	if err := SyncJSONProviderConfig(path, []string{"amp", "mcpServers"}, nil); err != nil {
		t.Fatal(err)
	}
	data, err = os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	if json.Unmarshal(data, &parsed) != nil {
		t.Fatal("invalid updated config")
	}
	var doc map[string]any
	_ = json.Unmarshal(data, &doc)
	servers := doc["amp"].(map[string]any)["mcpServers"].(map[string]any)
	if _, ok := servers["goddard_new"]; ok || servers["custom"] == nil {
		t.Fatal("managed cleanup changed unrelated server")
	}
	for _, invalid := range []string{`{invalid`, `[]`, `{"amp":null}`, `{"amp":{"mcpServers":1}}`} {
		if err := os.WriteFile(path, []byte(invalid), 0600); err != nil {
			t.Fatal(err)
		}
		if err := SyncJSONProviderConfig(path, []string{"amp", "mcpServers"}, entries); err == nil {
			t.Fatal("invalid configuration accepted")
		}
		after, err := os.ReadFile(path)
		if err != nil || string(after) != invalid {
			t.Fatal("invalid configuration was modified")
		}
	}
}
