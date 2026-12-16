package storage

import (
	"encoding/json"
	"testing"
)

func TestSessionTurnDefaultsAndInvalidCheckpoint(t *testing.T) {
	value, ok := decodeSessionTurn([]byte(`{"id":"00000000000040008000000000000001","turn_count":1,"status":"completed","started_at":2,"checkpoint":{"turn_count":1,"git_ref":"r","status":"ready","created_at":3}}`))
	if !ok {
		t.Fatal("legacy turn rejected")
	}
	checkpoint := value["checkpoint"].(map[string]any)
	if value["provider_turn_started"] != false || value["completed_at"] != nil || checkpoint["additions"] != uint64(0) || checkpoint["deletions"] != uint64(0) {
		t.Fatalf("defaults: %+v", value)
	}
	encoded, _ := json.Marshal(checkpoint)
	var decoded map[string]any
	_ = json.Unmarshal(encoded, &decoded)
	if len(decoded["files"].([]any)) != 0 {
		t.Fatalf("files: %s", encoded)
	}
	for _, raw := range []string{
		`[{"id":"00000000000040008000000000000001","turn_count":1,"status":"completed","started_at":2,"provider_turn_started":null}]`,
		`[{"id":"00000000000040008000000000000001","turn_count":1,"status":"future","started_at":2}]`,
		`[{"id":"00000000000040008000000000000001","turn_count":1,"status":"completed","started_at":2,"checkpoint":{"turn_count":1,"git_ref":"r","status":"ready","created_at":3,"files":null}}]`,
	} {
		if _, err := normalizeSessionTurns(map[string]json.RawMessage{"turns": json.RawMessage(raw)}); err == nil {
			t.Errorf("accepted %s", raw)
		}
	}
}
