package storage

import (
	"reflect"
	"testing"
)

func TestSwitchProviderCursorsPreservesOutgoingAndFencesResume(t *testing.T) {
	current := map[string]any{"provider": "codex", "threadId": "outgoing"}
	resume := map[string]any{"provider": "claude", "sessionId": "saved"}
	boundary := map[string]any{"messages": uint64(4), "blocks": uint64(2)}
	suspended := []map[string]any{
		{"provider": "codex", "cursor": map[string]any{"provider": "codex", "threadId": "old"}, "boundary": boundary},
		{"provider": "claude", "cursor": resume, "boundary": boundary},
	}
	got, entries, restarted, err := switchProviderCursors("claude", current, suspended, resume, false, boundary)
	if err != nil || restarted || !reflect.DeepEqual(got, resume) || len(entries) != 1 || !reflect.DeepEqual(entries[0]["cursor"], current) || !reflect.DeepEqual(entries[0]["boundary"], boundary) {
		t.Fatalf("resume=%v entries=%v restarted=%v err=%v", got, entries, restarted, err)
	}
	if len(suspended) != 2 || suspended[0]["cursor"].(map[string]any)["threadId"] != "old" {
		t.Fatal("switch modified original suspended sessions")
	}
	stale := map[string]any{"provider": "claude", "sessionId": "stale"}
	if _, _, _, err := switchProviderCursors("claude", current, suspended, stale, false, boundary); err == nil {
		t.Fatal("accepted stale resume cursor")
	}
	if _, _, restarted, err := switchProviderCursors("claude", current, suspended, nil, false, boundary); err != nil || !restarted {
		t.Fatalf("discarding saved cursor should restart: %v %v", restarted, err)
	}
}

func TestSwitchProviderCursorsAntigravityRequiresACP(t *testing.T) {
	cursor := map[string]any{"provider": "antigravity", "conversationId": "old"}
	boundary := map[string]any{"messages": uint64(1), "blocks": uint64(0)}
	suspended := []map[string]any{{"provider": "antigravity", "cursor": cursor, "boundary": boundary}}
	got, entries, restarted, err := switchProviderCursors("antigravity", nil, suspended, cursor, false, boundary)
	if err != nil || got != nil || !restarted || len(entries) != 0 {
		t.Fatalf("legacy resume=%v entries=%v restarted=%v err=%v", got, entries, restarted, err)
	}
	got, _, restarted, err = switchProviderCursors("antigravity", nil, suspended, cursor, true, boundary)
	if err != nil || !reflect.DeepEqual(got, cursor) || restarted {
		t.Fatalf("ACP resume=%v restarted=%v err=%v", got, restarted, err)
	}
	_, entries, _, err = switchProviderCursors("codex", cursor, nil, nil, false, boundary)
	if err != nil || len(entries) != 0 {
		t.Fatalf("saved legacy outgoing cursor: %v %v", entries, err)
	}
}
