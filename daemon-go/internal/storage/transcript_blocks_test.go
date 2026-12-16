package storage

import (
	"encoding/json"
	"testing"
)

func TestTranscriptBlocksDecodeLegacyAndRejectMalformed(t *testing.T) {
	legacy := []byte(`{"after_message":2,"content":{"kind":"reasoning","data":{"content":"thinking","started_at_ms":1,"finished_at_ms":2}}}`)
	block, ok := decodeTranscriptBlock(legacy)
	if !ok {
		t.Fatal("legacy reasoning rejected")
	}
	data := block["content"].(map[string]any)["data"].([]map[string]any)
	if len(data) != 1 || data[0]["kind"] != "reasoning" || data[0]["complete"] != true || data[0]["reasoning"].(map[string]any)["content"] != "thinking" {
		t.Fatalf("legacy block: %+v", block)
	}
	for _, raw := range []string{
		`[{"after_message":0,"content":{"kind":"activities","data":[{"id":"00000000000040008000000000000001","kind":"command","title":"x","complete":true,"failed":null}]}}]`,
		`[{"after_message":0,"content":{"kind":"activities","data":[{"id":"00000000000040008000000000000001","kind":"future","title":"x","complete":true}]}}]`,
		`[{"after_message":0,"content":{"kind":"activities","data":[{"id":"00000000000040008000000000000001","kind":"tool","title":"x","complete":true,"image_urls":[null]}]}}]`,
		`[{"after_message":0,"content":{"kind":"activities","data":[{"id":"00000000000040008000000000000001","kind":"tool","title":"x","complete":true,"file_changes":[{"path":"a","status":"future"}]}]}}]`,
	} {
		if _, err := normalizeTranscriptBlocks(map[string]json.RawMessage{"transcript_blocks": json.RawMessage(raw)}); err == nil {
			t.Errorf("accepted %s", raw)
		}
	}
}
