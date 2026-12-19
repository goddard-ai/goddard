package storage

import (
	"encoding/json"
	"slices"
	"strings"
	"testing"
)

func TestGeneratedImageWindowKeepsBlobAndDefersLargeInlineData(t *testing.T) {
	tool := "image_gen"
	const ref = "waku-blob:1234567890abcdef.png"
	urls := []string{ref, "data:image/png;base64," + strings.Repeat("a", 20_000)}
	entry, err := activityEntry(indexActivity{
		ID: "00000000-0000-4000-8000-000000000001", Kind: "tool", Title: "Image Generation",
		ToolName: &tool, ImageURLs: urls, Complete: true,
	}, indexBlock{}, 0)
	if err != nil {
		t.Fatal(err)
	}
	var compact indexActivity
	if entry.Compact == nil || json.Unmarshal([]byte(*entry.Compact), &compact) != nil {
		t.Fatal("missing or invalid compact activity")
	}
	if !slices.Equal(compact.ImageURLs, []string{ref}) {
		t.Fatal("compact activity should retain only the blob reference")
	}
	if len(entry.Payloads) != 1 || entry.Payloads[0].Field != "image_urls" {
		t.Fatal("missing image URL payload")
	}
	var full []string
	if err := json.Unmarshal(entry.Payloads[0].Content, &full); err != nil || !slices.Equal(full, urls) {
		t.Fatalf("image URL payload lost original values or order: %v", err)
	}
}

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
		"messages": json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000001","role":"user","content":"hello","created_at":1,"streaming":false}]`),
		"transcript_blocks": json.RawMessage(`[{"after_message":1,"turn_id":null,"content":{"kind":"activities","data":[{"id":"00000000-0000-4000-8000-000000000002","kind":"tool","title":"last","detail":null,"complete":true}]}},
		{"after_message":0,"turn_id":null,"content":{"kind":"activities","data":[{"id":"00000000-0000-4000-8000-000000000005","kind":"tool","title":"first","detail":null,"complete":true}]}},
		{"after_message":0,"turn_id":null,"content":{"kind":"activities","data":[{"id":"00000000-0000-4000-8000-000000000004","kind":"tool","title":"same anchor","detail":null,"complete":true}]}}]`),
	}
	entries, err := FlattenTranscript(session)
	if err != nil {
		t.Fatal(err)
	}
	if len(entries) != 4 || entries[0].ID != "00000000-0000-4000-8000-000000000005" || entries[1].ID != "00000000-0000-4000-8000-000000000004" ||
		entries[2].Kind != "message" || entries[3].ID != "00000000-0000-4000-8000-000000000002" || entries[0].BlockIndex == nil || *entries[0].BlockIndex != 1 {
		t.Fatalf("wrong flattened order: %+v", entries)
	}
	raw, err := serdeText("\\u2028\u2028<&")
	if err != nil || !strings.Contains(raw, `\\u2028`) || !strings.Contains(raw, "\u2028") || !strings.Contains(raw, "<&") {
		t.Fatalf("serialized unicode: %q, %v", raw, err)
	}
}
