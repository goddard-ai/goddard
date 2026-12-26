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
