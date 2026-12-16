package storage

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
)

func TestMCPServerSettingsPersistenceAndValidation(t *testing.T) {
	invalid := []string{`null`, `[{}]`, `[{"id":"x","transport":"unknown"}]`, `[{"id":"x","transport":"stdio"}]`, `[{"id":"x","transport":"stdio","command":"x","args":[null]}]`, `[{"id":"x","transport":"stdio","command":"x","env":{"x":null}}]`, `[{"id":"x","transport":"http","url":null}]`, `[{"id":"x","transport":"http","url":"x","headers":null}]`, `[{"id":"x","transport":"http","url":"x","providers":["unknown"]}]`}
	for _, raw := range invalid {
		if _, err := decodeMCPServerSettings(json.RawMessage(raw)); err == nil {
			t.Fatal("invalid MCP setting accepted")
		}
	}
	root := t.TempDir()
	marker := filepath.Join(root, "must-not-run")
	doc, err := json.Marshal(map[string]any{"mcp_servers": []any{map[string]any{"id": "fixture", "transport": "stdio", "command": "touch " + marker, "env": map[string]any{"KEY": "synthetic"}}}})
	if err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(root, "settings.json")
	codec := PartialDaemonSettingsCodec{}
	secretStore := NewFileOnlySecretStore(root)
	owner, err := OpenPartialSettingsOwner(context.Background(), path, nil, codec, secretStore, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err = owner.Replace(context.Background(), doc, nil); err != nil {
		t.Fatal(err)
	}
	expected := owner.Get()
	owner, err = OpenPartialSettingsOwner(context.Background(), path, nil, codec, secretStore, nil)
	if err != nil {
		t.Fatal(err)
	}
	equalSettingsJSON(t, owner.Get(), expected)
	if _, err = os.Stat(marker); !os.IsNotExist(err) {
		t.Fatal("MCP command executed while persisting settings")
	}
}
