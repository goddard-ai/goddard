package providerbridge

import (
	"bytes"
	"encoding/json"
	"net/http"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
)

func TestDelayedSteerResponsesLeaveSuccessorRunning(t *testing.T) {
	var child, out bytes.Buffer
	c := streamSession{session: "session", prompt: "original", out: json.NewEncoder(&out), cop: &copilotSession{active: true, in: &child, calls: map[int]string{}}}
	for _, id := range []string{"first", "second"} {
		if err := c.steer(id, id); err != nil || out.Len() != 0 {
			t.Fatalf("premature confirmation: %v", err)
		}
	}
	c.prompt = "successor"
	for _, msg := range []object{
		{"id": 2.0, "error": object{"message": "refused"}},
		{"id": 2.0, "result": object{}},
		{"id": 1.0, "result": object{"messageId": "confirmed"}},
	} {
		if err := c.copilotResponse(msg); err != nil {
			t.Fatal(err)
		}
	}
	if c.prompt != "successor" || len(c.steers) != 0 {
		t.Fatal("delayed steer changed successor or leaked callback")
	}
	dec := json.NewDecoder(&out)
	for _, want := range []string{"second", "first"} {
		var msg object
		if err := dec.Decode(&msg); err != nil || msg["id"] != want || obj(obj(msg["result"])["_meta"])["goddardSteerAccepted"] != (want == "first") {
			t.Fatalf("unexpected response %v (%v)", msg, err)
		}
	}
	if dec.More() {
		t.Fatal("duplicate steer response")
	}
}

func TestOpenCodeSteerUnconfirmedPromotion(t *testing.T) {
	var out bytes.Buffer
	requests := 0
	client := &providers.OpenCodeClient{Request: func(method, path string, body []byte, limit int64) ([]byte, bool) {
		requests++
		if method == http.MethodPost {
			return []byte(`{"data":{"id":"queued","sessionID":"session","delivery":"queue"}}`), true
		}
		if method != http.MethodPatch || path != "/api/session/session/inbox/queued" {
			t.Fatalf("unexpected promotion %s %s", method, path)
		}
		return nil, false
	}}
	c := streamSession{session: "session", prompt: "active", out: json.NewEncoder(&out), oc: &openCodeSession{client: client}}
	if err := c.steer("steer", "note"); err != nil || requests != 2 || c.prompt != "active" || !bytes.Contains(out.Bytes(), []byte(`"goddardSteerAccepted":null`)) {
		t.Fatalf("ambiguous promotion: %v %s", err, out.Bytes())
	}
}
