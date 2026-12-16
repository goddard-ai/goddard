package storage

import (
	"encoding/json"
	"testing"
)

func TestQueuedMessageDefaultsAndRejectsMalformedFields(t *testing.T) {
	message, ok := decodeQueuedMessage([]byte(`{"id":"00000000000040008000000000000001","content":"hello","created_at":1,"configuration":{"provider":"openCode2","options":{"mode":"plan"}},"source":{"agent":{}}}`))
	if !ok {
		t.Fatal("valid queued message rejected")
	}
	config := message["configuration"].(map[string]any)
	options := config["options"].(map[string]any)
	if config["provider"] != "openCode" || options["mode"] != "ask" || options["model"] != nil || message["source"].(map[string]any)["agent"].(map[string]any)["sentBy"] != nil {
		t.Fatalf("defaults: %+v", message)
	}
	for _, raw := range []string{
		`[{"id":"00000000000040008000000000000001","content":"x","created_at":1,"hidden":null}]`,
		`[{"id":"00000000000040008000000000000001","content":"x","created_at":1,"attachments":null}]`,
		`[{"id":"00000000000040008000000000000001","content":"x","created_at":1,"source":{"agent":{"sentBy":"bad"}}}]`,
		`[{"id":"00000000000040008000000000000001","content":"x","created_at":1,"configuration":{"provider":"codex","options":{"mode":"future"}}}]`,
	} {
		if _, err := normalizeQueuedMessages(map[string]json.RawMessage{"queued_messages": json.RawMessage(raw)}); err == nil {
			t.Errorf("accepted %s", raw)
		}
	}
}
