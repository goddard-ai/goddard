package storage

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestCodexCommandProjection(t *testing.T) {
	activity, work, err := codexCommandActivity(json.RawMessage(`{"type":"commandExecution","id":"one","command":"  git status  ","cwd":"/repo","status":"failed","exitCode":2,"durationMs":35,"processId":123,"aggregatedOutput":"fatal\n"}`), true, 4000)
	if err != nil || activity["arguments"] != "git status" || activity["display_target"] != "git status" || activity["output"] != "fatal\n\nExit code: 2" || activity["detail"] != "fatal" || activity["failed"] != true {
		t.Fatalf("activity: %+v %v", activity, err)
	}
	if work["status"] != "failed" || work["exitCode"] != int64(2) || work["durationMs"] != uint64(35) || work["controlId"] != "123" || work["output"] != "fatal\n" {
		t.Fatalf("background work: %+v", work)
	}
	activity, work, err = codexCommandActivity(json.RawMessage(`{"type":"commandExecution","id":"two","command":"run","status":"failed","aggregatedOutput":"{\"stdout\":\"failure\"}"}`), true, 4000)
	if err != nil || activity["output"] != "failure" || activity["detail"] != `{"stdout":"failure"}` || work["output"] != `{"stdout":"failure"}` {
		t.Fatalf("structured failure: activity=%+v work=%+v err=%v", activity, work, err)
	}
}

func TestCodexClassifiedCommandActions(t *testing.T) {
	for _, tc := range []struct{ action, kind, title, target string }{
		{`{"type":"read","path":"/repo/src/file.go"}`, "fileRead", "Read file", "/repo/src/file.go"},
		{`{"type":"listFiles","path":"src"}`, "fileList", "List files", "src"},
		{`{"type":"search","query":"needle","path":"src"}`, "fileSearch", "Search files", "needle"},
	} {
		raw := json.RawMessage(`{"type":"commandExecution","id":"one","command":"inspect","cwd":"/repo","commandActions":[` + tc.action + `],"aggregatedOutput":"{\"stdout\":\"text\"}"}`)
		activity, work, err := codexCommandActivity(raw, true, 4000)
		if err != nil || activity["kind"] != tc.kind || activity["title"] != tc.title || activity["display_target"] != tc.target || activity["output"] != `{"stdout":"text"}` || work["command"] != "inspect" {
			t.Fatalf("%s: activity=%+v work=%+v err=%v", tc.kind, activity, work, err)
		}
		var arguments map[string]any
		if json.Unmarshal([]byte(activity["arguments"].(string)), &arguments) != nil || arguments["command"] != "inspect" || arguments["action"] == nil {
			t.Fatalf("%s arguments: %+v", tc.kind, activity)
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

func TestCodexCommandDescriptionDoesNotInterruptReplay(t *testing.T) {
	thread := "thread"
	state := StableProjectionState{CodexThread: &thread}
	session := map[string]json.RawMessage{"turns": json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000002","turn_count":1,"status":"running","started_at":1}]`), "messages": json.RawMessage(`[]`), "transcript_blocks": json.RawMessage(`[]`)}
	pages := []json.RawMessage{
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/started","params":{"threadId":"thread","item":{"type":"commandExecution","id":"one","command":"go test ./...","description":"Run unit tests"}}}}}`),
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/agentMessage/delta","params":{"threadId":"thread","itemId":"answer","delta":"done"}}}}`),
	}
	var events []StableDriverEvent
	_, _, err := projectStablePage(SessionColumns{Provider: "codex"}, session, pages, 4, 4000, func() (string, error) { return "00000000-0000-4000-8000-000000000001", nil }, &state, &events, nil)
	if err != nil {
		t.Fatal(err)
	}
	var activity, text bool
	for _, event := range events {
		if event.Kind == "richActivity" {
			var payload struct {
				Description string `json:"display_description"`
			}
			if err := json.Unmarshal(event.Payload, &payload); err != nil {
				t.Fatal(err)
			}
			activity = payload.Description == "Run unit tests"
		}
		if event.Kind == "textDelta" && string(event.Payload) == `"done"` {
			text = true
		}
	}
	if !activity || !text {
		t.Fatalf("description or subsequent text missing: %+v", events)
	}
}

func TestCodexCommandTruncationKeepsBackgroundWork(t *testing.T) {
	command := "apply_patch\n*** Begin Patch\n*** Add File: x\n+" + strings.Repeat("文", 8100) + "\n*** End Patch"
	raw, err := json.Marshal(map[string]any{"type": "commandExecution", "id": "cmd", "command": command})
	if err != nil {
		t.Fatal(err)
	}
	activity, work, err := codexCommandActivity(raw, true, 1)
	if err != nil {
		t.Fatal(err)
	}
	args, _ := activity["arguments"].(string)
	prefix, ok := strings.CutSuffix(args, "\n\n… output truncated")
	if !ok || len([]rune(prefix)) != 8000 || activity["kind"] != "command" || activity["file_changes"] != nil || work["command"] != command {
		t.Fatal("expected bounded display JSON and the full background command without a partial patch")
	}
}
