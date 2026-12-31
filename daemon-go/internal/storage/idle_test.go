package storage

import (
	"encoding/json"
	"testing"
)

func TestRuntimeEvictable(t *testing.T) {
	for _, tc := range []struct {
		name, field, raw string
		want             bool
	}{
		{"resumable", "", "", true},
		{"busy", "status", `"waiting"`, false},
		{"active turn", "turns", `[{"status":"running"}]`, false},
		{"incomplete history", "turns", `{}`, false},
		{"unhydrated", "detail_loaded", "false", false},
		{"private", "incognito", "true", false},
		{"pending", "queued_messages", `[{"content":"pending"}]`, false},
		{"unknown queue", "queued_messages", "null", false},
		{"nonpersistent employee", "boss_managed", "true", false},
		{"missing cursor", "provider_cursor", "null", false},
		{"empty cursor", "provider_cursor", `{"provider":"codex","threadId":""}`, false},
		{"other provider", "provider_cursor", `{"provider":"claude","sessionId":"other"}`, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			s := NewLiveSessions(nil)
			row := sessionFields{"provider": json.RawMessage(`"codex"`), "status": json.RawMessage(`"idle"`), "turns": json.RawMessage(`[{"status":"completed"}]`), "provider_cursor": json.RawMessage(`{"provider":"codex","threadId":"fixture"}`)}
			if tc.field != "" {
				row[tc.field] = json.RawMessage(tc.raw)
			}
			s.sessions["task"] = row
			if got := s.RuntimeEvictable("task", true); got != tc.want {
				t.Fatalf("evictable = %v", got)
			}
			if s.RuntimeEvictable("task", false) {
				t.Fatal("legacy Codex cannot resume")
			}
		})
	}
}

func TestRuntimeEvictableBeforeFirstTurn(t *testing.T) {
	s := NewLiveSessions(nil)
	row := sessionFields{"status": json.RawMessage(`"idle"`), "turns": json.RawMessage("[]"), "messages": json.RawMessage("[ ]")}
	s.sessions["task"] = row
	if !s.RuntimeEvictable("task", false) {
		t.Fatal("unused session requires a cursor")
	}
	row["messages"] = json.RawMessage(`[{"content":"hello"}]`)
	if s.RuntimeEvictable("task", false) {
		t.Fatal("existing conversation needs a cursor")
	}
}
