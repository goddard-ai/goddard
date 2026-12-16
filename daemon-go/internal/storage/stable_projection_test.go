package storage

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestStableTextProjectionRespectsActivityBoundaryAndStopsOnUnknown(t *testing.T) {
	turn := "00000000-0000-4000-8000-000000000001"
	session := map[string]json.RawMessage{
		"turns":             json.RawMessage(`[{"id":"` + turn + `","turn_count":1,"status":"running","started_at":1}]`),
		"messages":          json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000002","turn_id":"` + turn + `","role":"assistant","content":"A complete thought.","created_at":1,"streaming":false}]`),
		"transcript_blocks": json.RawMessage(`[{"after_message":1,"turn_id":"` + turn + `","activities":[{"id":"00000000-0000-4000-8000-000000000003","complete":false,"reasoning":{"content":"thinking","started_at_ms":1000,"finished_at_ms":0}}]}]`),
	}
	input := cloneSession(session)
	columns := SessionColumns{UpdatedAt: 1}
	events := []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + turn + `","delta":"Next"}}`), json.RawMessage(`{"event":{"kind":"turnDelta","delta":" piece"}}`)}
	id := func() (string, error) { return "00000000-0000-4000-8000-000000000004", nil }
	updated, got, err := ProjectStableTextPage(columns, session, events, 5, 5500, id)
	if err != nil {
		t.Fatal(err)
	}
	if updated.UpdatedAt != 5 || !strings.Contains(string(got["messages"]), `"content":"Next piece"`) || !strings.Contains(string(got["transcript_blocks"]), `"finished_at_ms":5500`) || !strings.Contains(string(got["transcript_blocks"]), `"complete":true`) {
		t.Fatalf("bad projected text: %s %s", got["messages"], got["transcript_blocks"])
	}
	if string(session["messages"]) != string(input["messages"]) || string(session["transcript_blocks"]) != string(input["transcript_blocks"]) {
		t.Fatal("projection changed the source session")
	}
	_, rejected, err := ProjectStableTextPage(columns, session, append(events, json.RawMessage(`{"event":{"kind":"requestOpened"}}`)), 5, 5500, id)
	if err == nil || rejected != nil {
		t.Fatal("unsupported event produced an applicable candidate")
	}
}
