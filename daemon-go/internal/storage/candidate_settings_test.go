package storage

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
)

func TestCandidateSettingsPreservesPrivateAndUnknownFields(t *testing.T) {
	path := filepath.Join(t.TempDir(), "settings.json")
	current := []byte(`{"integrations_proxy_token":"test-token","future_setting":42}`)
	view, err := (PartialDaemonSettingsCodec{}).PublicDocument(current)
	if err != nil {
		t.Fatal(err)
	}
	var request map[string]json.RawMessage
	if err := json.Unmarshal(view, &request); err != nil {
		t.Fatal(err)
	}
	request[ComposerDraftsSetting] = json.RawMessage(`true`)
	update, _ := json.Marshal(request)
	if _, err := SaveCandidateSettings(path, current, update, nil); err != nil {
		t.Fatal(err)
	}
	saved, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	var fields map[string]json.RawMessage
	if err := json.Unmarshal(saved, &fields); err != nil {
		t.Fatal(err)
	}
	if string(fields["integrations_proxy_token"]) != `"test-token"` || string(fields["future_setting"]) != "42" || string(fields[ComposerDraftsSetting]) != "true" {
		t.Fatal("settings write failed to preserve the original document")
	}
	request["keep_awake"] = json.RawMessage(`true`)
	update, _ = json.Marshal(request)
	if _, err := SaveCandidateSettings(path, saved, update, nil); err == nil {
		t.Fatal("unimplemented setting change succeeded")
	}
}

func TestCandidateIntegrationDisconnectPreservesOtherSettings(t *testing.T) {
	path := filepath.Join(t.TempDir(), "settings.json")
	current := []byte(`{"integrations":[{"id":"github","variantId":"default","providers":["codex"]},{"id":"linear","variantId":"read-only"}],"integrations_proxy_token":"fixture","future_setting":42}`)
	if err := os.WriteFile(path, current, 0600); err != nil {
		t.Fatal(err)
	}
	if _, err := DisconnectCandidateIntegration(path, current, "github", func(_, _ []byte) error { return os.ErrPermission }); err == nil {
		t.Fatal("disconnected despite rejected provider effects")
	}
	saved, err := os.ReadFile(path)
	if err != nil || string(saved) != string(current) {
		t.Fatal("rejected disconnection changed settings")
	}
	public, err := DisconnectCandidateIntegration(path, current, "github", func(_, _ []byte) error { return nil })
	if err != nil {
		t.Fatal(err)
	}
	saved, err = os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	items, err := ReadIntegrationSettings(saved)
	if err != nil || len(items) != 1 || items[0].ID != "linear" {
		t.Fatal("disconnection removed the wrong integration settings")
	}
	var doc map[string]json.RawMessage
	if err := json.Unmarshal(saved, &doc); err != nil || string(doc["future_setting"]) != "42" || string(doc["integrations_proxy_token"]) != `"fixture"` {
		t.Fatal("disconnection changed unrelated settings")
	}
	var publicFields map[string]json.RawMessage
	if err := json.Unmarshal(public, &publicFields); err != nil || publicFields["integrations_proxy_token"] != nil {
		t.Fatal("disconnection published private settings")
	}
}
