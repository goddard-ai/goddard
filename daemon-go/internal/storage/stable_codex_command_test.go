package storage

import (
	"encoding/json"
	"testing"
)

func TestCodexCommandProjectionAndUnsupportedShapes(t *testing.T) {
	activity, work, err := codexCommandActivity(json.RawMessage(`{"type":"commandExecution","id":"one","command":"  git status  ","cwd":"/repo","status":"failed","exitCode":2,"durationMs":35,"processId":123,"aggregatedOutput":"fatal\n"}`), true, 4000)
	if err != nil || activity["arguments"] != "git status" || activity["display_target"] != "git status" || activity["output"] != "fatal\n\nExit code: 2" || activity["detail"] != "fatal" || activity["failed"] != true {
		t.Fatalf("activity: %+v %v", activity, err)
	}
	if work["status"] != "failed" || work["exitCode"] != int64(2) || work["durationMs"] != uint64(35) || work["controlId"] != "123" || work["output"] != "fatal\n" {
		t.Fatalf("background work: %+v", work)
	}
	for _, raw := range []string{
		`{"type":"commandExecution","id":"one","command":"apply_patch <<EOF"}`,
		`{"type":"commandExecution","id":"one","command":"cat file","commandActions":[{"type":"read"}]}`,
		`{"type":"commandExecution","id":"one","command":"echo","aggregatedOutput":"{\"stdout\":\"hello\"}"}`,
	} {
		if _, _, err := codexCommandActivity(json.RawMessage(raw), true, 4000); err == nil {
			t.Fatalf("unsupported command accepted: %s", raw)
		}
	}
}

func TestCodexCommandOutputDeltaIsEphemeralAndFiltered(t *testing.T) {
	thread := "thread"
	state := StableProjectionState{CodexThread: &thread}
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	var events []StableDriverEvent
	pages := []json.RawMessage{
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/commandExecution/outputDelta","params":{"threadId":"other","itemId":"one","delta":"leak"}}}}`),
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/commandExecution/outputDelta","params":{"threadId":"thread","itemId":"one","delta":"hello"}}}}`),
	}
	_, _, err := projectStablePage(SessionColumns{Provider: "codex"}, session, pages, 4, 4000, func() (string, error) { return "", nil }, &state, &events, nil)
	if err != nil || len(events) != 1 || events[0].Kind != "backgroundWork" || events[0].Replayable || string(events[0].Payload) != `{"delta":"hello","key":{"kind":"process","providerId":"one"},"type":"outputDelta"}` {
		t.Fatalf("output delta: %+v %v", events, err)
	}
}
