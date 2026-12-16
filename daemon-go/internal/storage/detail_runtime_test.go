package storage

import "testing"

func TestDecodeDetailFieldsRuntimeValidation(t *testing.T) {
	for _, raw := range []string{
		`{"provider":"codex","provider":"claude","runtime_mode":"ask"}`,
		`{"provider":"codex","runtime_mode":"ask","context_usage":{"tokens":null}}`,
		`{"provider":"codex","runtime_mode":"ask","runtime_event_cursor":{"runtime_id":"bad","epoch":"00000000000040008000000000000002","sequence":1}}`,
		`{"provider":"codex","runtime_mode":"ask","sandboxed":null}`,
	} {
		if _, err := decodeDetailFields([]byte(raw)); err == nil {
			t.Errorf("accepted %s", raw)
		}
	}
	fields, err := decodeDetailFields([]byte(`{"provider":"openCode2","runtime_mode":"plan","context_usage":{"tokens":1},"future":1}`))
	if err != nil || string(fields["provider"]) != `"openCode"` || string(fields["runtime_mode"]) != `"ask"` || fields["future"] != nil {
		t.Fatalf("fields %+v %v", fields, err)
	}
}
