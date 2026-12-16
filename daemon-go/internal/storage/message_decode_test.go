package storage

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestDecodeStoredMessagesRejectsMalformedOptionalFields(t *testing.T) {
	badNotice := `{"type":"providerSwitched","from":"codex","to":"claude","restarted":null}`
	row := StoredMessageColumns{ID: "00000000000040008000000000000001", Role: "user", Content: "hello", Attachments: `[{"path":"/a","mention":"a","name":"a","is_dir":false,"is_image":false},{"path":"/bad"}]`, Atoms: `[{"label":"a","label":"b","payload":"p"}]`, Notice: &badNotice, CreatedAt: -1}
	messages := DecodeStoredMessages([]StoredMessageColumns{row})
	if len(messages) != 1 || messages[0]["id"] != "00000000-0000-4000-8000-000000000001" || messages[0]["created_at"] != ^uint64(0) {
		t.Fatalf("message: %+v", messages)
	}
	for _, field := range []string{"attachments", "atoms", "notice"} {
		if _, exists := messages[0][field]; exists {
			t.Errorf("malformed %s retained", field)
		}
	}
	encoded, err := json.Marshal(messages)
	if err != nil || !strings.Contains(string(encoded), `"turn_id":null`) {
		t.Fatalf("missing nil turn: %s %v", encoded, err)
	}
}
