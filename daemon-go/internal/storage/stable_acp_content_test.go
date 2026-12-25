package storage

import (
	"encoding/json"
	"os"
	"strings"
	"testing"
)

func TestDevinNonTextChunksMatchRustAndPreserveReasoning(t *testing.T) {
	binary := os.Getenv("GODDARD_PROJECTION_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_PROJECTION_ORACLE to the Rust projection oracle")
	}
	deltas := []string{
		`{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"before"}}`,
		`{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"\n\n"}}`,
		`{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":""}}`,
		`{"sessionUpdate":"agent_message_chunk","content":{"type":"image","data":"fixture","mimeType":"image/png"}}`,
		`{"sessionUpdate":"agent_thought_chunk","content":{"type":"audio","data":"fixture","mimeType":"audio/wav"}}`,
		`{"sessionUpdate":"agent_message_chunk","content":{"type":"resource_link","name":"file","uri":"file:///fixture"}}`,
		`{"sessionUpdate":"agent_thought_chunk","content":{"type":"resource","resource":{"uri":"file:///fixture","text":"fixture"}}}`,
		`{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"after"}}`,
	}
	rust := rustNativeEvents(t, binary, deltas, "devin")
	got := goNativeEvents(t, "devin", deltas)
	// The Go forwarder buffers newline-only reasoning until the next text;
	// Rust's raw driver emits it separately.
	if len(rust) != 3 || len(got) != 3 || rust[0].Kind != "reasoningDelta" || got[0].Kind != "reasoningDelta" || string(got[2].Payload) != `"\n\nafter"` {
		t.Fatalf("Go %+v Rust %+v", got, rust)
	}
}

func TestDevinNonTextChunksKeepHistoricalBoundaryAndRejectMalformed(t *testing.T) {
	const old = "10000000-0000-4000-8000-000000000001"
	const runtime = "10000000-0000-4000-8000-000000000002"
	session := sessionSaveFields(`{"turns":[{"id":"` + old + `","status":"completed"}],"messages":[],"transcript_blocks":[]}`)
	state := StableProjectionState{SettledRuntimeTurns: map[string]bool{runtime: true}, RuntimeTurnProducts: map[string]string{runtime: old}, ReasoningPending: map[string]uint8{runtime: 2}}
	for _, delta := range []string{
		`{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":""}}`,
		`{"sessionUpdate":"agent_message_chunk","content":{"type":"image","data":"fixture","mimeType":"image/png"}}`,
		`{"sessionUpdate":"agent_thought_chunk","content":{"type":"resource_link","name":"file","uri":"file:///fixture"}}`,
	} {
		event := json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + runtime + `","delta":` + delta + `}}`)
		_, candidate, next, err := ProjectStablePage(SessionColumns{Provider: "devin"}, session, []json.RawMessage{event}, 1, 1000, func() (string, error) { t.Fatal("unexpected identity"); return "", nil }, state)
		if err != nil || next.ReasoningPending[runtime] != 2 || next.HistoricalChanged {
			t.Fatalf("lost pending boundary: %+v %v", next, err)
		}
		session, state = candidate, next
	}
	for _, delta := range []string{
		`{"sessionUpdate":"agent_message_chunk","content":{"type":"image","data":"fixture"}}`,
		`{"sessionUpdate":"agent_thought_chunk","content":{"type":"future","data":"fixture"}}`,
	} {
		event := json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + runtime + `","delta":` + delta + `}}`)
		_, candidate, _, err := ProjectStablePage(SessionColumns{Provider: "devin"}, session, []json.RawMessage{event}, 1, 1000, func() (string, error) { return "", nil }, state)
		if err == nil || candidate != nil || !strings.Contains(err.Error(), "reconciliation") {
			t.Fatalf("malformed accepted: %s %v", delta, err)
		}
	}
}
