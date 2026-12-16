package storage

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestSplitSessionToolTextThresholdAndAmbiguity(t *testing.T) {
	const id = "00000000-0000-4000-8000-000000000001"
	for _, test := range []struct {
		name              string
		text              string
		anchor            int
		duplicate, pruned bool
		want              int
	}{
		{name: "below", text: strings.Repeat("x", 65535)},
		{name: "exact-bytes", text: strings.Repeat("é", 32768), want: 2},
		{name: "invalid-anchor", text: strings.Repeat("x", 65536), anchor: 2},
		{name: "duplicate-id", text: strings.Repeat("x", 65536), duplicate: true},
		{name: "pruned", text: strings.Repeat("x", 65536), pruned: true},
	} {
		t.Run(test.name, func(t *testing.T) {
			activity := map[string]any{"id": id, "kind": "tool", "title": "work", "detail": "", "output": test.text, "complete": true}
			items := []any{activity}
			if test.duplicate {
				items = append(items, activity)
			}
			data := map[string]any{"details_pruned": test.pruned, "transcript_blocks": []any{map[string]any{"after_message": test.anchor, "content": map[string]any{"kind": "activities", "data": items}}}}
			encoded, err := json.Marshal(data)
			if err != nil {
				t.Fatal(err)
			}
			detail, count, err := splitSessionToolText(string(encoded), 1)
			if err != nil || count != test.want {
				t.Fatalf("count=%d want=%d err=%v", count, test.want, err)
			}
			if test.want == 0 && detail != string(encoded) {
				t.Fatal("inline detail changed")
			}
			if test.want != 0 {
				if strings.Contains(detail, test.text) {
					t.Fatal("large text remains inline")
				}
				var decoded struct {
					Blocks []struct {
						Content struct {
							Data []map[string]json.RawMessage `json:"data"`
						} `json:"content"`
					} `json:"transcript_blocks"`
				}
				if err := json.Unmarshal([]byte(detail), &decoded); err != nil {
					t.Fatal(err)
				}
				if _, exists := decoded.Blocks[0].Content.Data[0]["detail"]; exists {
					t.Fatal("empty detail was not split")
				}
			}
		})
	}
}
