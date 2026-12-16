package storage

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestCustomCommandSettingsMatchRustSerialization(t *testing.T) {
	raw := []byte(`{"custom_commands":[{"id":"161BB5C7-F758-410C-9D39-A93483D1AD38","script":"printf synthetic\n","unknown":true},{"id":"07cb3e33-a1f5-4c8c-a4d7-a2d3dac7ac6f","name":"Fixture","icon":"git_hub","shell":"/bin/sh","script":"printf another","close_on_success":true,"created_by_task":"68FC32F8-9C2C-416F-A37F-F94CDD135148"}],"future_setting":{"keep":true},"auto_prompts":[]}`)
	codec := PartialDaemonSettingsCodec{Development: true}
	got, changed, err := codec.Decode(raw)
	if err != nil || changed {
		t.Fatalf("decode: %v %v", changed, err)
	}
	want, err := os.ReadFile(filepath.Join("testdata", "rust-settings-custom-commands.json"))
	if err != nil {
		t.Fatal(err)
	}
	equalSettingsJSON(t, got, want)
}

func TestCustomCommandSettingsValidateRustIconsAndFields(t *testing.T) {
	raw, err := os.ReadFile(filepath.Join("testdata", "rust-custom-command-icons.json"))
	if err != nil {
		t.Fatal(err)
	}
	var icons []string
	if json.Unmarshal(raw, &icons) != nil || len(icons) != 37 {
		t.Fatal("invalid Rust icon fixture")
	}
	for _, icon := range icons {
		if !validCustomCommandIcon(icon) {
			t.Fatalf("Rust icon rejected: %s", icon)
		}
	}
	if validCustomCommandIcon("future_icon") {
		t.Fatal("unknown icon accepted")
	}
	for _, raw := range []string{`null`, `[{}]`, `[{"id":"invalid","script":"x"}]`, `[{"id":"161bb5c7-f758-410c-9d39-a93483d1ad38","script":null}]`, `[{"id":"161bb5c7-f758-410c-9d39-a93483d1ad38","script":"x","icon":null}]`, `[{"id":"161bb5c7-f758-410c-9d39-a93483d1ad38","script":"x","icon":"future_icon"}]`, `[{"id":"161bb5c7-f758-410c-9d39-a93483d1ad38","script":"x","close_on_success":null}]`, `[{"id":"161bb5c7-f758-410c-9d39-a93483d1ad38","script":"x","created_by_task":"bad"}]`, `[{"id":"161bb5c7-f758-410c-9d39-a93483d1ad38","script":"x","script":"y"}]`} {
		if _, err := decodeCustomCommandSettings(json.RawMessage(raw)); err == nil {
			t.Fatal("invalid command settings accepted")
		}
	}
}

func TestCustomCommandSettingsPersistWithoutExecutingScripts(t *testing.T) {
	ctx := context.Background()
	root := t.TempDir()
	path := filepath.Join(root, "settings.json")
	marker := filepath.Join(root, "must-not-exist")
	secrets := &SecretStore{dir: filepath.Join(root, "secrets")}
	codec := PartialDaemonSettingsCodec{}
	owner, err := OpenPartialSettingsOwner(ctx, path, nil, codec, secrets, nil)
	if err != nil {
		t.Fatal(err)
	}
	doc, err := json.Marshal(map[string]any{"custom_commands": []any{map[string]any{"id": "161bb5c7-f758-410c-9d39-a93483d1ad38", "script": "touch " + marker}}})
	if err != nil {
		t.Fatal(err)
	}
	if err = owner.Replace(ctx, doc, nil); err != nil {
		t.Fatal(err)
	}
	expected := owner.Get()
	owner, err = OpenPartialSettingsOwner(ctx, path, nil, codec, secrets, nil)
	if err != nil {
		t.Fatal(err)
	}
	equalSettingsJSON(t, owner.Get(), expected)
	if !strings.Contains(string(owner.Get()), marker) {
		t.Fatal("script text was lost")
	}
	if _, err = os.Stat(marker); !os.IsNotExist(err) {
		t.Fatal("stored script was executed")
	}
}
