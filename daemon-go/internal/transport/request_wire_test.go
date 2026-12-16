package transport

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestRequestEnvelope(t *testing.T) {
	const id = "67e55044-10b1-426f-9247-bb680e5fe0c8"
	valid := `{"type":"request","requestId":"` + id + `","sessionId":"00000000000000000000000000000000","runtimeId":"` + id + `","command":{"type":"getSettings"}}`
	got, err := DecodeRequestEnvelope([]byte(valid))
	if err != nil || got.RequestID != id || got.SessionID != nilRequestID || !json.Valid(got.Command) {
		t.Fatalf("%+v %v", got, err)
	}
	for _, bad := range []string{
		strings.Replace(valid, `"type":"request"`, `"type":"hello"`, 1),
		strings.Replace(valid, `"requestId":"`+id+`",`, "", 1),
		strings.Replace(valid, `"sessionId":"00000000000000000000000000000000"`, `"sessionId":null`, 1),
		strings.Replace(valid, `"runtimeId":"`+id+`"`, `"runtimeId":"bad"`, 1),
		strings.Replace(valid, `"command":{"type":"getSettings"}`, `"command":null`, 1),
		strings.Replace(valid, `"type":"getSettings"`, `"type":"getSettings","type":"start"`, 1),
		strings.TrimSuffix(valid, "}") + `,"requestId":"` + id + `"}`,
		valid + `{}`,
	} {
		if _, err := DecodeRequestEnvelope([]byte(bad)); err == nil {
			t.Errorf("accepted %s", bad)
		}
	}
}
func TestRecoverMalformedRequestID(t *testing.T) {
	const id = "67e55044-10b1-426f-9247-bb680e5fe0c8"
	cases := []struct {
		input string
		want  bool
	}{
		{`{"requestId":"` + id + `","command":null}`, true},
		{`{"requestId":"bad","requestId":"` + id + `"}`, true},
		{`{"requestId":"` + nilRequestID + `"}`, false},
		{`{"requestId":null}`, false}, {`{"requestId":"bad"}`, false}, {`{"requestId":"` + id + `"`, false},
	}
	for _, tt := range cases {
		got, ok := RecoverRequestID([]byte(tt.input))
		if ok != tt.want || (ok && got != id) {
			t.Errorf("%s -> %s %v", tt.input, got, ok)
		}
	}
}
