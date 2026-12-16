package storage

import (
	"encoding/json"
	"reflect"
	"testing"
)

func TestTaskMetadataEditDecodingAndApplication(t *testing.T) {
	tests := []struct {
		raw      string
		expected map[string]any
	}{
		{`{"type":"rename","title":"  New title  "}`, map[string]any{"title": "New title", "agent_rename_allowed": false}},
		{`{"type":"archive","archived_at":42}`, map[string]any{"archived_at": float64(42)}},
		{`{"type":"archive"}`, map[string]any{"archived_at": nil}},
		{`{"type":"placement","pinned_at":7,"dormant_at":null,"dormant_exempt_until":9}`, map[string]any{"pinned_at": float64(7), "dormant_at": nil, "dormant_exempt_until": float64(9)}},
		{`{"type":"workspace","workspace":{"kind":"worktree","path":"/tmp/project","name":"project","borrowed":false},"moved_from":"/repo"}`, map[string]any{"workspace": map[string]any{"kind": "worktree", "path": "/tmp/project", "name": "project"}, "workspace_moved_from": "/repo"}},
		{`{"type":"workspace","workspace":{"kind":"worktree","path":"/tmp/project"}}`, map[string]any{"workspace": map[string]any{"kind": "worktree", "path": "/tmp/project", "name": ""}, "workspace_moved_from": nil}},
		{`{"type":"configuration","configuration":{"provider":"codex","options":{"mode":"plan","model":"model","reasoningEffort":"high"}},"auto_route":false,"route_decision":null}`, map[string]any{"provider": "codex", "runtime_mode": "ask", "model": "model", "reasoning_effort": "high", "service_tier": nil, "context_window": nil, "auto_route": false, "route_decision": nil}},
	}
	for _, tc := range tests {
		edit, err := DecodeTaskMetadataEdit(json.RawMessage(tc.raw))
		if err != nil {
			t.Fatalf("decode %s: %v", tc.raw, err)
		}
		original := map[string]json.RawMessage{"title": json.RawMessage(`"old"`), "messages": json.RawMessage(`[{"content":"preserve"}]`)}
		got, err := ApplyTaskMetadataEdit(original, edit)
		if err != nil {
			t.Fatal(err)
		}
		for key, want := range tc.expected {
			var value any
			if err = json.Unmarshal(got[key], &value); err != nil || !reflect.DeepEqual(value, want) {
				t.Errorf("%s %s=%v want %v (%v)", tc.raw, key, value, want, err)
			}
		}
		if string(original["title"]) != `"old"` || string(got["messages"]) != `[{"content":"preserve"}]` {
			t.Fatal("edit mutated its input or unrelated transcript")
		}
	}
	for _, raw := range []string{
		`{"type":"rename","title":null}`, `{"type":"rename","title":"a","title":"b"}`, `{"type":"archive","archived_at":-1}`,
		`{"type":"placement","pinned_at":1.5}`, `{"type":"workspace","workspace":{"kind":"bad"}}`,
		`{"type":"configuration","configuration":{"provider":"codex","options":{"mode":"auto"}},"auto_route":null}`,
		`{"type":"configuration","configuration":{"provider":"codex","options":{"mode":"auto"}},"auto_route":true,"route_decision":{"bad":true}}`,
		`{"type":"unknown"}`,
	} {
		if _, err := DecodeTaskMetadataEdit(json.RawMessage(raw)); err == nil {
			t.Errorf("accepted %s", raw)
		}
	}
}
