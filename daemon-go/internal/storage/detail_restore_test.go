package storage

import (
	"encoding/json"
	"errors"
	"strings"
	"testing"
)

func TestRestoreDetailTextIntegrity(t *testing.T) {
	const id = "00000000-0000-4000-8000-000000000002"
	data := `{"history_generation":3,"transcript_blocks":[{"after_message":0,"content":{"kind":"activities","data":[{"id":"` + id + `","detail":null}]}}]}`
	rows := &StoredDetailRows{Data: data, HistoryGeneration: 3, ToolTextFields: 2, ToolText: []StoredToolText{{EntryID: id, Field: "detail", Content: "detail"}, {EntryID: id, Field: "output", Content: "output"}}}
	got, err := RestoreDetailText(rows)
	if err != nil {
		t.Fatal(err)
	}
	var decoded struct {
		Blocks []struct {
			Content struct {
				Data []map[string]any `json:"data"`
			} `json:"content"`
		} `json:"transcript_blocks"`
	}
	if err := json.Unmarshal(got, &decoded); err != nil {
		t.Fatal(err)
	}
	activity := decoded.Blocks[0].Content.Data[0]
	if activity["detail"] != "detail" || activity["output"] != "output" {
		t.Fatalf("restored: %s", got)
	}
	for _, tc := range []struct {
		name   string
		mutate func(*StoredDetailRows)
	}{
		{"stale generation", func(r *StoredDetailRows) { r.HistoryGeneration++ }},
		{"missing payload", func(r *StoredDetailRows) { r.ToolText = r.ToolText[:1] }},
		{"unknown activity", func(r *StoredDetailRows) { r.ToolText[0].EntryID = "00000000-0000-4000-8000-000000000003" }},
		{"duplicate field", func(r *StoredDetailRows) { r.ToolText[1].Field = "detail" }},
		{"already inline", func(r *StoredDetailRows) { r.Data = strings.Replace(r.Data, `"detail":null`, `"detail":"inline"`, 1) }},
	} {
		t.Run(tc.name, func(t *testing.T) {
			copy := *rows
			copy.ToolText = append([]StoredToolText(nil), rows.ToolText...)
			tc.mutate(&copy)
			if _, err := RestoreDetailText(&copy); err == nil {
				t.Fatal("accepted inconsistent detail")
			}
		})
	}
	rows.ToolText = nil
	if _, err := RestoreDetailText(rows); !errors.Is(err, errIncompleteToolText) {
		t.Fatalf("missing payload: %v", err)
	}
}
