package storage

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestTranscriptMetadataUsesRustFieldOrderAndDefaults(t *testing.T) {
	tests := []struct{ field, raw, want string }{
		{"notice", `{"type":"bossNeedsHandoff","project":"P","employee":"00000000-0000-4000-8000-000000000001"}`, `{"type":"bossNeedsHandoff","employee":"00000000-0000-4000-8000-000000000001","project":"P","outcome":null}`},
		{"notice", `{"type":"providerSwitched","to":"claude","from":"codex"}`, `{"type":"providerSwitched","from":"codex","to":"claude"}`},
		{"notice", `{"type":"transferReceived","peerName":"A","title":"T","path":"/a","isDir":true,"isImage":false,"sizeBytes":2}`, `{"type":"transferReceived","peerName":"A","title":"T","path":"/a","isDir":true,"isImage":false,"sizeBytes":2,"entryCount":0}`},
		{"reference", `{"worktree":"/work","projectRoot":"/repo"}`, `{"projectRoot":"/repo","worktree":"/work"}`},
	}
	for _, tt := range tests {
		got, err := serializeMessageMetadata(json.RawMessage(tt.raw), tt.field)
		if err != nil || got != tt.want {
			t.Errorf("%s: got %s, %v; want %s", tt.field, got, err, tt.want)
		}
	}
}
func TestFlattenTranscriptKeepsAnchorOrderAndUnicode(t *testing.T) {
	session := map[string]json.RawMessage{
		"messages":          json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000001","role":"user","content":"hello","created_at":1,"streaming":false}]`),
		"transcript_blocks": json.RawMessage(`[{"after_message":1,"turn_id":null,"content":{"kind":"activities","data":[{"id":"00000000-0000-4000-8000-000000000002","kind":"tool","title":"last","detail":null,"complete":true}]}},{"after_message":0,"turn_id":null,"content":{"kind":"activities","data":[{"id":"00000000-0000-4000-8000-000000000003","kind":"tool","title":"first","detail":null,"complete":true}]}}]`),
	}
	entries, err := FlattenTranscript(session)
	if err != nil {
		t.Fatal(err)
	}
	if len(entries) != 3 || entries[0].ID != "00000000-0000-4000-8000-000000000003" || entries[1].Kind != "message" || entries[2].ID != "00000000-0000-4000-8000-000000000002" || *entries[0].BlockIndex != 1 {
		t.Fatalf("wrong flattened order: %+v", entries)
	}
	raw, err := serdeText("\\u2028\u2028<&")
	if err != nil || !strings.Contains(raw, `\\u2028`) || !strings.Contains(raw, "\u2028") || !strings.Contains(raw, "<&") {
		t.Fatalf("serialized unicode: %q, %v", raw, err)
	}
}
