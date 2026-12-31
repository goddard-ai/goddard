package storage

import (
	"encoding/json"
	"testing"
)

func TestCodexGoalNotificationsPreserveManagedAuthority(t *testing.T) {
	thread := "thread"
	state := StableProjectionState{CodexThread: &thread}
	base := map[string]json.RawMessage{"turns": json.RawMessage(`[]`), "messages": json.RawMessage(`[]`)}
	columns := SessionColumns{Provider: "codex"}
	apply := func(session map[string]json.RawMessage, event string) (map[string]json.RawMessage, []StableDriverEvent) {
		t.Helper()
		var emitted []StableDriverEvent
		_, candidate, err := projectStablePage(columns, session, []json.RawMessage{json.RawMessage(event)}, 5, 5000, func() (string, error) { return "", nil }, &state, &emitted, nil)
		if err != nil {
			t.Fatal(err)
		}
		return candidate, emitted
	}
	updated := `{"event":{"kind":"turnDelta","delta":{"method":"thread/goal/updated","params":{"threadId":"thread","goal":{"objective":"Ship","status":"active","tokenBudget":100,"extra":true}}}}}`
	candidate, emitted := apply(base, updated)
	if string(candidate["thread_goal"]) != `{"objective":"Ship","status":"active","timeUsedSeconds":0,"tokenBudget":100,"tokensUsed":0}` || len(emitted) != 1 || emitted[0].Kind != "goalUpdated" || string(emitted[0].Payload) != string(candidate["thread_goal"]) {
		t.Fatalf("goal update: %s %+v", candidate["thread_goal"], emitted)
	}
	cleared := `{"event":{"kind":"turnDelta","delta":{"method":"thread/goal/cleared","params":{"threadId":"thread"}}}}`
	candidate, emitted = apply(candidate, cleared)
	if len(candidate["thread_goal"]) != 0 || len(emitted) != 1 || string(emitted[0].Payload) != "null" {
		t.Fatalf("goal clear: %s %+v", candidate["thread_goal"], emitted)
	}
	managed := map[string]json.RawMessage{"turns": json.RawMessage(`[]`), "messages": json.RawMessage(`[]`), "thread_goal": json.RawMessage(`{"objective":"Managed","status":"active","managedId":"00000000-0000-4000-8000-000000000003","tokensUsed":0,"timeUsedSeconds":0}`)}
	for _, event := range []string{updated, cleared,
		`{"event":{"kind":"goalUpdated","threadId":"thread","goal":null}}`,
		`{"event":{"kind":"goalUpdated","threadId":"thread","goal":{"objective":"Ship","status":"active"}}}`,
	} {
		candidate, emitted = apply(managed, event)
		if string(candidate["thread_goal"]) != string(managed["thread_goal"]) || len(emitted) != 1 {
			t.Fatalf("managed goal overwritten: %s %+v", candidate["thread_goal"], emitted)
		}
	}
	for _, event := range []string{
		`{"event":{"kind":"goalUpdated","threadId":"thread"}}`,
		`{"event":{"kind":"goalUpdated","threadId":"child","goal":null}}`,
		`{"event":{"kind":"goalUpdated","threadId":"thread","goal":{"objective":"bad","status":"unknown"}}}`,
		`{"event":{"kind":"turnDelta","delta":{"method":"thread/goal/updated","params":{"threadId":"child","goal":{"objective":"bad","status":"active"}}}}}`,
		`{"event":{"kind":"turnDelta","delta":{"method":"thread/goal/updated","params":{"threadId":"thread","goal":{"objective":"bad","status":"unknown"}}}}}`,
	} {
		_, emitted = apply(base, event)
		if len(emitted) != 0 {
			t.Fatalf("invalid or foreign goal emitted: %+v", emitted)
		}
	}
}
