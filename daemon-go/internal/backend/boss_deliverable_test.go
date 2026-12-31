package backend

import (
	"encoding/json"
	"testing"
)

func TestDeliverableWireFields(t *testing.T) {
	const id = "10000000-0000-4000-8000-000000000001"
	for kind, key := range map[string]string{"pinDeliverable": "pinned", "archiveDeliverable": "archived", "sweepDeliverable": "dormant"} {
		for _, value := range []string{"true", "false", "null", "1"} {
			raw := json.RawMessage(`{"type":"` + kind + `","id":"` + id + `","` + key + `":` + value + `}`)
			op, err := parseDeliverable(kind, raw)
			if (err == nil) != (value == "true" || value == "false") || err == nil && (op.ID != id || op.Value != (value == "true")) {
				t.Fatal(kind, value, op, err)
			}
		}
	}
	for _, raw := range []string{`{"type":"publishDeliverable","path":"/file","reference":null}`, `{"type":"publishDeliverable","path":"/file","name":12}`, `{"type":"publishDeliverable","path":"/file","sourcePath":"/other"}`, `{"type":"publishDeliverable","path":"/file","path":"/other"}`} {
		if _, err := parseDeliverable("publishDeliverable", json.RawMessage(raw)); err == nil {
			t.Fatal("accepted invalid publication", raw)
		}
	}
}
