package storage

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestActiveReasoningBoundarySurvivesReplacement(t *testing.T) {
	const product = "10000000-0000-4000-8000-000000000001"
	const runtime = "10000000-0000-4000-8000-000000000002"
	const message = "10000000-0000-4000-8000-000000000003"
	thread := "thread"
	for _, provider := range []string{"devin", "codex"} {
		for _, count := range []int{1, 2} {
			t.Run(provider+string(rune('0'+count)), func(t *testing.T) {
				session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + product + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[{"after_message":0,"turn_id":"` + product + `","content":{"kind":"activities","data":[{"id":"` + message + `","kind":"reasoning","complete":false,"reasoning":{"content":"earlier","started_at_ms":1,"finished_at_ms":0}}]}}]`)}
				state := StableProjectionState{RuntimeTurnProducts: map[string]string{runtime: product}, CodexThread: &thread, CodexReasoningCursors: map[string]stableCodexReasoningCursor{runtime: {Thread: thread, NativeTurn: "native", Item: "item", Index: 1}}}
				event := func(text string) json.RawMessage {
					delta := any(map[string]any{"sessionUpdate": "agent_thought_chunk", "content": map[string]any{"type": "text", "text": text}})
					if provider == "codex" {
						delta = map[string]any{"method": "item/reasoning/textDelta", "params": map[string]any{"threadId": "thread", "turnId": "native", "itemId": "item", "contentIndex": 1, "delta": text}}
					}
					data, err := json.Marshal(map[string]any{"event": map[string]any{"kind": "turnDelta", "turnId": runtime, "delta": delta}})
					if err != nil {
						t.Fatal(err)
					}
					return data
				}
				var events []json.RawMessage
				for i := 0; i < count; i++ {
					events = append(events, event("\n"))
				}
				_, saved, first, err := ProjectStablePage(SessionColumns{Provider: provider}, session, events, 3, 3000, func() (string, error) { return message, nil }, state)
				if err != nil || first.ReasoningPending[runtime] != uint8(count) || first.ReasoningPendingChanges[runtime] != uint8(count) {
					t.Fatalf("checkpoint: %+v %v", first, err)
				}
				first.ActiveReasoningTurn = ""
				first.PendingReasoningNewlines = 0
				first.CodexTurn = nil
				first.CodexReasoningItem = nil
				_, got, next, err := ProjectStablePage(SessionColumns{Provider: provider}, saved, []json.RawMessage{event("later")}, 4, 4000, func() (string, error) { return message, nil }, first)
				expected := `earlierlater`
				if count == 2 {
					expected = `earlier\n\nlater`
				}
				if err != nil || !strings.Contains(string(got["transcript_blocks"]), expected) || next.ReasoningPending[runtime] != 0 || next.ReasoningPendingChanges[runtime] != 0 {
					t.Fatalf("restore: %s %+v %v", got["transcript_blocks"], next, err)
				}
				if first.ReasoningPending[runtime] != uint8(count) {
					t.Fatal("input checkpoint was mutated")
				}
			})
		}
	}
}

func TestActiveReasoningBoundaryOwnershipAndTerminal(t *testing.T) {
	const product = "10000000-0000-4000-8000-000000000001"
	const runtime = "10000000-0000-4000-8000-000000000002"
	const other = "10000000-0000-4000-8000-000000000003"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + product + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	newID := func() (string, error) { return "10000000-0000-4000-8000-000000000004", nil }
	newline := json.RawMessage(`{"event":{"kind":"turnDelta","turnId":"` + runtime + `","delta":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"\n"}}}}`)
	unbound := StableProjectionState{RuntimeTurnProducts: map[string]string{}}
	if _, got, _, err := ProjectStablePage(SessionColumns{Provider: "devin"}, session, []json.RawMessage{newline}, 3, 3000, newID, unbound); err == nil || got != nil {
		t.Fatal("unowned active boundary was acknowledged")
	}
	terminal := json.RawMessage(`{"event":{"kind":"turnCompleted","turnId":"` + runtime + `","result":{"status":"done"}}}`)
	state := StableProjectionState{RuntimeTurnProducts: map[string]string{runtime: product}, ReasoningPending: map[string]uint8{runtime: 2, other: 1}, ActiveReasoningTurn: runtime, PendingReasoningNewlines: 2}
	_, _, next, err := ProjectStablePage(SessionColumns{Provider: "devin"}, session, []json.RawMessage{terminal}, 3, 3000, newID, state)
	if err != nil || next.ReasoningPending[runtime] != 0 || next.ReasoningPendingChanges[runtime] != 0 || next.ReasoningPending[other] != 1 || next.ActiveReasoningTurn != "" || next.PendingReasoningNewlines != 0 {
		t.Fatalf("terminal cleanup: %+v %v", next, err)
	}
	state.IgnoredRuntimeTurns = map[string]bool{runtime: true}
	state.ActiveReasoningTurn = other
	state.PendingReasoningNewlines = 1
	_, _, next, err = ProjectStablePage(SessionColumns{Provider: "devin"}, session, []json.RawMessage{terminal}, 3, 3000, newID, state)
	if err != nil || next.ReasoningPending[runtime] != 0 || next.ReasoningPending[other] != 1 || next.ActiveReasoningTurn != other || next.PendingReasoningNewlines != 1 {
		t.Fatalf("ignored terminal affected successor: %+v %v", next, err)
	}
}
