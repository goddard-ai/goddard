package storage

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestLateCodexSearchAndCitationStayWithSettledTurn(t *testing.T) {
	const old = "10000000-0000-4000-8000-000000000001"
	const successor = "10000000-0000-4000-8000-000000000002"
	const runtime = "10000000-0000-4000-8000-000000000003"
	const oldMessage = "10000000-0000-4000-8000-000000000004"
	const nextMessage = "10000000-0000-4000-8000-000000000005"
	const activity = "10000000-0000-4000-8000-000000000006"
	thread, nextNative, nextItem := "thread", "next-native", "next-item"
	state := StableProjectionState{SettledRuntimeTurns: map[string]bool{runtime: true}, RuntimeTurnProducts: map[string]string{runtime: old}, CodexThread: &thread, CodexTurn: &nextNative, CodexMessageItem: &nextItem, CodexCitations: map[string]string{"next": "next-url"}, CodexTextCursors: map[string]stableCodexTextCursor{runtime: {Thread: thread, NativeTurn: "old-native", MessageItem: ptrString("old-item"), Numbers: map[string]uint64{"earlier": 1}, Next: 2}}}
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + old + `","status":"completed"},{"id":"` + successor + `","status":"running"}]`), "messages": json.RawMessage(`[{"id":"` + oldMessage + `","turn_id":"` + old + `","role":"assistant","content":"Before","created_at":1,"streaming":false},{"id":"` + nextMessage + `","turn_id":"` + successor + `","role":"user","content":"Next","created_at":2,"streaming":false}]`), "transcript_blocks": json.RawMessage(`[{"after_message":1,"turn_id":"` + old + `","content":{"kind":"activities","data":[{"id":"` + activity + `","source_id":"search","kind":"search","title":"Search","complete":false,"failed":false}]}}]`)}
	event := func(method string, params map[string]any) json.RawMessage {
		params["threadId"] = "thread"
		params["turnId"] = "old-native"
		raw, _ := json.Marshal(map[string]any{"event": map[string]any{"kind": "turnDelta", "turnId": runtime, "delta": map[string]any{"method": method, "params": params}}})
		return raw
	}
	search := event("item/completed", map[string]any{"item": map[string]any{"id": "search", "type": "webSearch", "results": []any{map[string]any{"ref_id": "late", "url": "https://late.test"}}}})
	partial := event("item/agentMessage/delta", map[string]any{"itemId": "old-item", "delta": " \ue200ci"})
	newID := func() (string, error) { return "10000000-0000-4000-8000-000000000007", nil }
	for _, bad := range []json.RawMessage{
		json.RawMessage(strings.Replace(string(search), "old-native", "foreign", 1)),
		json.RawMessage(strings.Replace(string(search), `"threadId":"thread"`, `"threadId":"foreign"`, 1)),
	} {
		if _, result, _, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, []json.RawMessage{bad}, 3, 3000, newID, state); err == nil || result != nil {
			t.Fatal("unqualified late search was acknowledged")
		}
	}
	cols, first, next, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, []json.RawMessage{search, partial}, 3, 3000, newID, state)
	if err != nil || next.CodexTextCursors[runtime].Buffer != "\ue200ci" || next.CodexTextCursors[runtime].Citations["late"] != "https://late.test" {
		t.Fatalf("late search checkpoint: %s %+v %v", first["transcript_blocks"], next, err)
	}
	if *next.CodexTurn != nextNative || *next.CodexMessageItem != nextItem || next.CodexCitations["late"] != "" {
		t.Fatal("successor parser changed")
	}
	restored := StableProjectionState{SettledRuntimeTurns: map[string]bool{runtime: true}, RuntimeTurnProducts: map[string]string{runtime: old}, CodexThread: &thread, CodexTurn: &nextNative, CodexMessageItem: &nextItem, CodexTextCursors: next.CodexTextCursors}
	tail := event("item/agentMessage/delta", map[string]any{"itemId": "old-item", "delta": "te\ue202late\ue201"})
	_, got, final, err := ProjectStablePage(cols, first, []json.RawMessage{tail}, 4, 4000, newID, restored)
	if err != nil || !strings.Contains(string(got["messages"]), `Before [2](https://late.test)`) || final.CodexTextCursors[runtime].Numbers["late"] != 2 || final.CodexTextCursors[runtime].Buffer != "" {
		t.Fatalf("late citation: %s %+v %v", got["messages"], final, err)
	}
	if !strings.Contains(string(got["messages"]), `"content":"Next"`) || *final.CodexTurn != nextNative || *final.CodexMessageItem != nextItem {
		t.Fatal("successor changed")
	}
	bad := json.RawMessage(strings.Replace(string(tail), "old-native", "foreign", 1))
	if _, result, _, err := ProjectStablePage(cols, first, []json.RawMessage{bad}, 4, 4000, newID, restored); err == nil || result != nil {
		t.Fatal("foreign native turn was acknowledged")
	}
}

func ptrString(value string) *string { return &value }

func TestCodexTerminalRetainsCitationOwnershipAndClearsPartialMarker(t *testing.T) {
	const product = "10000000-0000-4000-8000-000000000001"
	const runtime = "10000000-0000-4000-8000-000000000002"
	thread, native := "thread", "native"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + product + `","status":"running"}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	state := StableProjectionState{CodexThread: &thread, CodexTurn: &native, RuntimeTurnProducts: map[string]string{runtime: product}, SettledRuntimeTurns: map[string]bool{}, CodexTextCursors: map[string]stableCodexTextCursor{runtime: {Thread: thread, NativeTurn: native, Citations: map[string]string{"r": "https://r.test"}, Buffer: "\ue200ci", Next: 1}}}
	terminal := json.RawMessage(`{"event":{"kind":"turnCompleted","turnId":"` + runtime + `","result":{"status":"done"}}}`)
	_, _, next, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, []json.RawMessage{terminal}, 3, 3000, func() (string, error) { return "10000000-0000-4000-8000-000000000003", nil }, state)
	cursor, ok := next.CodexTextCursors[runtime]
	if err != nil || !ok || cursor.Buffer != "" || cursor.Citations["r"] != "https://r.test" || next.CodexTextCursorChanges[runtime] == nil {
		t.Fatalf("terminal cursor: %+v %v", next, err)
	}
	if state.CodexTextCursors[runtime].Buffer != "\ue200ci" {
		t.Fatal("input cursor mutated")
	}
}
