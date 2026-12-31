package providerbridge

import (
	"bytes"
	"encoding/json"
	"testing"
)

func TestClaudeTranscript(t *testing.T) {
	for _, tc := range []struct{ delta, snapshot, fallback, want string }{
		{"hello", "hello", "hello", "hello"},
		{"he", "hello", "hello", "hello"},
		{"", "answer", "other", "answer"},
		{"", "", "fallback", "fallback"},
	} {
		var out bytes.Buffer
		c := streamSession{prompt: "turn", out: json.NewEncoder(&out)}
		for _, m := range []object{
			{"type": "assistant", "parent_tool_use_id": "sub", "message": object{"content": []any{object{"type": "text", "text": "private"}}}},
			{"type": "stream_event", "event": object{"type": "content_block_delta", "delta": object{"type": "text_delta", "text": tc.delta}}},
			{"type": "assistant", "message": object{"content": []any{object{"type": "text", "text": tc.snapshot}}}},
			{"type": "result", "subtype": "success", "result": tc.fallback},
		} {
			if err := c.native(m); err != nil {
				t.Fatal(err)
			}
		}
		var got string
		d := json.NewDecoder(&out)
		for d.More() {
			var m object
			if err := d.Decode(&m); err != nil {
				t.Fatal(err)
			}
			if m["method"] == "session/update" {
				update := obj(obj(m["params"])["update"])
				got += str(obj(update["content"])["text"])
			} else if m["id"] != "turn" || obj(m["result"])["stopReason"] != "end_turn" {
				t.Fatal(m)
			}
		}
		if got != tc.want || c.prompt != nil {
			t.Fatalf("%+v produced %q", tc, got)
		}
	}
}

func TestClaudeModelAcknowledgement(t *testing.T) {
	var out bytes.Buffer
	c := streamSession{model: "old", change: &modelChange{id: "host", nativeID: "expected", model: "new"}, out: json.NewEncoder(&out)}
	for _, id := range []string{"stale", "expected"} {
		subtype := "success"
		if id == "expected" {
			subtype = "error"
		}
		err := c.native(object{"type": "control_response", "response": object{"subtype": subtype, "request_id": id}})
		if (err != nil) != (id == "expected") || c.model != "old" || out.Len() != 0 {
			t.Fatalf("model activated on %s: %v", id, err)
		}
	}
}

func TestClaudeCancellationRejectsLatePermission(t *testing.T) {
	var child bytes.Buffer
	c := streamSession{session: "s", prompt: "p", child: json.NewEncoder(&child), pending: map[string]control{"tool": {request: "native"}}}
	if err := c.host(object{"method": "session/cancel", "params": object{"sessionId": "s"}}); err != nil {
		t.Fatal(err)
	}
	late := object{"id": "tool", "result": object{"outcome": object{"outcome": "selected", "optionId": "allow"}}}
	for range 2 {
		if err := c.host(late); err != nil {
			t.Fatal(err)
		}
	}
	if bytes.Count(child.Bytes(), []byte(`"behavior":"deny"`)) != 1 || bytes.Contains(child.Bytes(), []byte(`"allow"`)) {
		t.Fatal(child.String())
	}
}
