package storage

import (
	"encoding/json"
	"testing"
)

func TestProviderSwitchHandoffIsDeliveredOnceAndClearedOnTurnStart(t *testing.T) {
	turn := "00000000-0000-4000-8000-000000000001"
	session := map[string]json.RawMessage{
		"provider":                 json.RawMessage(`"devin"`),
		"pending_provider_context": json.RawMessage(`"history"`),
		"messages":                 json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000002","role":"system","content":"switched","created_at":1,"streaming":false,"notice":{"type":"providerSwitched","from":"codex","to":"devin"}}]`),
		"turns":                    json.RawMessage(`[{"id":"` + turn + `","turn_count":1,"status":"running","started_at":1}]`),
		"transcript_blocks":        json.RawMessage(`[]`),
	}
	for _, tc := range []struct{ input, want string }{{"continue", "history\n\ncontinue"}, {"history\n\ncontinue", "history\n\ncontinue"}} {
		got, err := providerSwitchInput(session, tc.input)
		if err != nil || got != tc.want {
			t.Fatalf("input=%q got=%q err=%v", tc.input, got, err)
		}
	}
	newID := func() (string, error) { t.Fatal("created another turn"); return "", nil }
	_, after, err := ProjectStableTextPage(SessionColumns{Provider: "devin"}, session, []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnStarted"}}`)}, 5, 5000, newID)
	if err != nil || saveNonNull(after["pending_provider_context"]) || !saveNonNull(session["pending_provider_context"]) {
		t.Fatalf("handoff was not cleared only on candidate: %s %v", after["pending_provider_context"], err)
	}
	if got, err := providerSwitchInput(after, "next"); err != nil || got != "next" {
		t.Fatalf("handoff was repeated: %q %v", got, err)
	}
	other := cloneSession(session)
	other["provider"] = json.RawMessage(`"codex"`)
	if got, err := providerSwitchInput(other, "continue"); err != nil || got != "continue" {
		t.Fatalf("foreign handoff used: %q %v", got, err)
	}
	_, after, err = ProjectStableTextPage(SessionColumns{Provider: "codex"}, other, []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnStarted"}}`)}, 5, 5000, newID)
	if err != nil || !saveNonNull(after["pending_provider_context"]) {
		t.Fatalf("foreign handoff cleared: %v", err)
	}
}
