package integrations

import (
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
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

const linearEntry = `{"type":"http","url":"http://127.0.0.1:9999/mcp/linear","headers":{"Authorization":"Bearer gmi-test"}}`

func TestProviderConfigTopLevelServers(t *testing.T) {
	const unmanaged = `{"mcpServers": {"mine": {"url": "x"}}}`
	entries := map[string]json.RawMessage{"goddard_linear": json.RawMessage(linearEntry)}
	for _, tc := range []struct {
		name, before string
		entries      map[string]json.RawMessage
		want         string
	}{
		{"create", "", entries, `{"mcpServers":{"goddard_linear":` + linearEntry + `}}`},
		{"merge", `{"theme":"dark","mcpServers":{"mine":{"url":"https://example.com"},"goddard_stale":{"url":"http://127.0.0.1:1/mcp/stale"}}}`, entries, `{"theme":"dark","mcpServers":{"mine":{"url":"https://example.com"},"goddard_linear":` + linearEntry + `}}`},
		{"clear", `{"mcpServers": {"goddard_linear": {}, "mine": {"url": "x"}}}`, nil, unmanaged},
		{"missing", "", nil, ""},
		{"untouched", unmanaged, nil, unmanaged},
	} {
		t.Run(tc.name, func(t *testing.T) {
			path := filepath.Join(t.TempDir(), "config.json")
			if tc.before != "" {
				if err := os.WriteFile(path, []byte(tc.before), 0600); err != nil {
					t.Fatal(err)
				}
			}
			if err := SyncJSONProviderConfig(path, []string{"mcpServers"}, tc.entries); err != nil {
				t.Fatal(err)
			}
			data, err := os.ReadFile(path)
			if tc.want == "" {
				if !os.IsNotExist(err) {
					t.Fatalf("expected missing file, got %v", err)
				}
				return
			}
			if err != nil {
				t.Fatal(err)
			}
			if tc.before == tc.want && string(data) != tc.before {
				t.Fatal("unmanaged file changed")
			}
			var got, want any
			if err := json.Unmarshal(data, &got); err != nil {
				t.Fatal(err)
			}
			if err := json.Unmarshal([]byte(tc.want), &want); err != nil {
				t.Fatal(err)
			}
			if !reflect.DeepEqual(got, want) {
				t.Fatal("unexpected server configuration")
			}
		})
	}
}

func TestProviderConfigRejectsArrayWithoutWriting(t *testing.T) {
	path := filepath.Join(t.TempDir(), "broken.json")
	const before = "[1, 2, 3]"
	if err := os.WriteFile(path, []byte(before), 0600); err != nil {
		t.Fatal(err)
	}
	entries := map[string]json.RawMessage{"goddard_linear": json.RawMessage(linearEntry)}
	if err := SyncJSONProviderConfig(path, []string{"mcpServers"}, entries); err == nil {
		t.Fatal("array accepted")
	}
	if data, err := os.ReadFile(path); err != nil || string(data) != before {
		t.Fatalf("array document changed: %v", err)
	}
}
