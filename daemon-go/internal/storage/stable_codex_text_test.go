package storage

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestStableCodexTextAcrossPagesAndForeignThreads(t *testing.T) {
	turn := "00000000-0000-4000-8000-000000000001"
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"` + turn + `","turn_count":1,"status":"running","started_at":1}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	thread := "thread-1"
	state := StableProjectionState{CodexThread: &thread}
	next := 1
	id := func() (string, error) {
		next++
		if next == 2 {
			return "00000000-0000-4000-8000-000000000002", nil
		}
		return "00000000-0000-4000-8000-000000000003", nil
	}
	first := []json.RawMessage{
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-1"}}}}}`),
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/agentMessage/delta","params":{"threadId":"foreign","turnId":"foreign-turn","delta":"leak"}}}}`),
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/agentMessage/delta","params":{"threadId":"thread-1","turnId":"turn-1","itemId":"a","delta":"alpha"}}}}`),
	}
	cols, session, state, err := ProjectStablePage(SessionColumns{Provider: "codex"}, session, first, 5, 5000, id, state)
	if err != nil || !strings.Contains(string(session["messages"]), `"content":"alpha"`) || state.CodexTurn == nil || *state.CodexTurn != "turn-1" {
		t.Fatalf("first page: %s %+v %v", session["messages"], state, err)
	}
	second := []json.RawMessage{
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/agentMessage/delta","params":{"threadId":"thread-1","turnId":"turn-1","itemId":"b","delta":"beta"}}}}`),
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/reasoning/textDelta","params":{"threadId":"thread-1","turnId":"turn-1","itemId":"r","contentIndex":0,"delta":"first"}}}}`),
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/reasoning/textDelta","params":{"threadId":"thread-1","turnId":"turn-1","itemId":"r","contentIndex":1,"delta":"second"}}}}`),
	}
	cols, session, state, err = ProjectStablePage(cols, session, second, 6, 6000, id, state)
	if err != nil || !strings.Contains(string(session["messages"]), `"content":"alpha\n\nbeta"`) || !strings.Contains(string(session["transcript_blocks"]), `"content":"first\n\nsecond"`) {
		t.Fatalf("second page: %s %s %v", session["messages"], session["transcript_blocks"], err)
	}
	old := *state.CodexMessageItem
	bad := []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/agentMessage/delta","params":{"threadId":"thread-1","turnId":"turn-1","itemId":"c","delta":"\ue200cite\ue201"}}}}`)}
	_, candidate, unchanged, err := ProjectStablePage(cols, session, bad, 7, 7000, id, state)
	if err == nil || candidate != nil || unchanged.CodexMessageItem == nil || *unchanged.CodexMessageItem != old {
		t.Fatal("unported citation was acknowledged or changed parser state")
	}
	bad = []json.RawMessage{json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"account/rateLimits/updated","params":{}}}}`)}
	if _, _, _, err = ProjectStablePage(cols, session, bad, 7, 7000, id, state); err == nil {
		t.Fatal("unsupported account notification was acknowledged")
	}
}
