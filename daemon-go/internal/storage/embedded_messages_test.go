package storage

import (
	"encoding/json"
	"testing"
)

func TestEmbeddedMessageValidation(t *testing.T) {
	message, ok := decodeEmbeddedMessage([]byte(`{"id":"00000000000040008000000000000001","role":"user","content":"hello","created_at":3,"streaming":false}`))
	if !ok || message["turn_id"] != nil || message["id"] != "00000000-0000-4000-8000-000000000001" {
		t.Fatalf("message %+v %v", message, ok)
	}
	for _, raw := range []string{
		`[{"id":"00000000000040008000000000000001","role":"user","content":"x","created_at":1,"streaming":false,"attachments":[{"path":"broken"}]}]`,
		`[{"id":"00000000000040008000000000000001","role":"user","content":"x","created_at":1,"streaming":false,"hidden":null}]`,
		`[{"id":"00000000000040008000000000000001","role":"user","content":"x","created_at":1,"streaming":false,"notice":{"type":"status","kind":"future"}}]`,
	} {
		if _, err := normalizeEmbeddedMessages(map[string]json.RawMessage{"messages": json.RawMessage(raw)}); err == nil {
			t.Errorf("accepted %s", raw)
		}
	}
}
