package storage

import (
	"strings"
	"testing"
)

func TestDecodeDetailFieldsRuntimeValidation(t *testing.T) {
	for _, raw := range []string{
		`{"provider":"codex","provider":"claude","runtime_mode":"ask"}`,
		`{"provider":"codex","runtime_mode":"ask","context_usage":{"tokens":null}}`,
		`{"provider":"codex","runtime_mode":"ask","runtime_event_cursor":{"runtime_id":"bad","epoch":"00000000000040008000000000000002","sequence":1}}`,
		`{"provider":"codex","runtime_mode":"ask","sandboxed":null}`,
	} {
		raw = strings.Replace(raw, "{", `{"id":"00000000000040008000000000000001","project_id":"00000000000040008000000000000002","title":"task","status":"idle","created_at":1,"updated_at":2,`, 1)
		if _, err := decodeDetailFields([]byte(raw)); err == nil {
			t.Errorf("accepted %s", raw)
		}
	}
	fields, err := decodeDetailFields([]byte(`{"id":"00000000000040008000000000000001","project_id":"00000000000040008000000000000002","title":"task","status":"idle","created_at":1,"updated_at":2,"provider":"openCode2","runtime_mode":"plan","context_usage":{"tokens":1},"future":1}`))
	if err != nil || string(fields["provider"]) != `"openCode"` || string(fields["runtime_mode"]) != `"ask"` || fields["future"] != nil {
		t.Fatalf("fields %+v %v", fields, err)
	}
}
