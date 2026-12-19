package storage

import (
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"reflect"
	"strings"
	"testing"
)

func rustNativeEvents(t *testing.T, binary string, deltas []string, args ...string) []StableDriverEvent {
	t.Helper()
	cmd := exec.CommandContext(t.Context(), binary, args...)
	cmd.Stdin = strings.NewReader(strings.Join(deltas, "\n"))
	output, err := cmd.Output()
	if err != nil {
		t.Fatal(err)
	}
	var events []StableDriverEvent
	if err := json.Unmarshal(output, &events); err != nil {
		t.Fatal(err)
	}
	return events
}

func goNativeEvents(t *testing.T, provider string, deltas []string) []StableDriverEvent {
	t.Helper()
	var state StableProjectionState
	if provider == "codex" {
		thread := "thread"
		state.CodexThread = &thread
	}
	counter := 1
	newID := func() (string, error) { counter++; return fmt.Sprintf("00000000-0000-4000-8000-%012d", counter), nil }
	session := sessionSaveFields(`{"turns":[{"id":"00000000-0000-4000-8000-000000000001","status":"running"}],"messages":[],"transcript_blocks":[]}`)
	var events []json.RawMessage
	for _, delta := range deltas {
		events = append(events, json.RawMessage(`{"event":{"kind":"turnDelta","delta":`+delta+`}}`))
	}
	var emitted []StableDriverEvent
	_, _, err := projectStablePage(SessionColumns{Provider: provider}, session, events, 5, 5000, newID, &state, &emitted, nil)
	if err != nil {
		t.Fatal(err)
	}
	if state.CodexCitationBuffer != "" {
		t.Fatalf("unconsumed citation %q", state.CodexCitationBuffer)
	}
	return emitted
}

func checkNativePayload(t *testing.T, got, want json.RawMessage) {
	t.Helper()
	var actual, reference any
	if err := json.Unmarshal(got, &actual); err != nil {
		t.Fatal(err)
	}
	if err := json.Unmarshal(want, &reference); err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(actual, reference) {
		t.Errorf("Go %s Rust %s", got, want)
	}
}

func TestNativeRequestsMatchRust(t *testing.T) {
	binary := os.Getenv("GODDARD_PROJECTION_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_PROJECTION_ORACLE to the Rust projection oracle")
	}
	for _, tc := range []struct{ provider, id, class, kind, subject string }{
		{"codex", `"native-id"`, "approval", "permission", `{"id":"native-id","method":"item/commandExecution/requestApproval","params":{"command":"read file"}}`},
		{"devin", "acp-original", "approval", "permission", `{"toolCall":{"toolCallId":"tool"},"options":[{"optionId":"yes","name":"Allow once","kind":"allow_once"},{"optionId":"no","name":"Deny","kind":"reject_once"}]}`},
		{"codex", "input", "input", "userInputRequested", `{"method":"item/tool/requestUserInput","params":{"threadId":"thread-1","turnId":"turn-1","itemId":"item-1","questions":[{"id":"deployment","header":"Environment","question":"Where should this deploy?","options":[{"label":"Preview","description":"Create a preview deployment"}],"isOther":true,"isSecret":false}]}}`},
	} {
		t.Run(tc.provider+"/"+tc.class, func(t *testing.T) {
			rust := rustNativeEvents(t, binary, []string{tc.subject}, tc.provider, tc.id)
			opening := fmt.Sprintf(`{"event":{"kind":"requestOpened","requestId":%q,"class":%q,"subject":%s}}`, tc.id, tc.class, tc.subject)
			got, err := ProjectStableRequest(tc.provider, json.RawMessage(opening))
			if err != nil {
				t.Fatal(err)
			}
			if len(rust) != 1 || rust[0].Kind != tc.kind || got.Kind != tc.kind {
				t.Fatalf("Go %s Rust %+v", got.Kind, rust)
			}
			checkNativePayload(t, got.Payload, rust[0].Payload)
		})
	}
}

func TestCodexGoalStreamMatchesRust(t *testing.T) {
	binary := os.Getenv("GODDARD_PROJECTION_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_PROJECTION_ORACLE to the Rust projection oracle")
	}
	update := func(thread string) string {
		return fmt.Sprintf(`{"method":"thread/goal/updated","params":{"threadId":%q,"turnId":null,"goal":{"threadId":"thread","objective":"Improve benchmark coverage","status":"active","tokenBudget":50000,"tokensUsed":12500,"timeUsedSeconds":90,"createdAt":1,"updatedAt":2}}}`, thread)
	}
	deltas := []string{update("thread"), update("other-thread"), `{"method":"thread/goal/cleared","params":{"threadId":"thread"}}`}
	rust := rustCodexEvents(t, binary, deltas)
	got := goCodexEvents(t, deltas)
	if len(rust) != 2 || len(got) != 2 {
		t.Fatalf("Go %d Rust %d expected update and clear", len(got), len(rust))
	}
	for i, event := range rust {
		if event.Kind != "goalUpdated" || got[i].Kind != event.Kind || (string(event.Payload) == "null") != (i == 1) {
			t.Fatalf("Go %+v Rust %+v", got[i], event)
		}
		checkNativePayload(t, got[i].Payload, event.Payload)
	}
}

func TestNativeTextStreamsMatchRust(t *testing.T) {
	binary := os.Getenv("GODDARD_PROJECTION_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_PROJECTION_ORACLE to the Rust projection oracle")
	}
	for provider, deltas := range map[string][]string{
		"codex": {
			`{"method":"turn/started","params":{"threadId":"thread","turn":{"id":"turn-1"}}}`,
			`{"method":"item/agentMessage/delta","params":{"threadId":"thread","turnId":"turn-1","itemId":"a","delta":"hello"}}`,
			`{"method":"item/reasoning/textDelta","params":{"threadId":"thread","turnId":"turn-1","itemId":"r","delta":"thinking"}}`,
			`{"method":"item/agentMessage/delta","params":{"threadId":"foreign","turnId":"turn-2","delta":"must not appear"}}`},
		"devin": {
			`{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ACP text"}}`,
			`{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"ACP thought"}}`},
	} {
		t.Run(provider, func(t *testing.T) {
			rust := rustNativeEvents(t, binary, deltas, provider)
			got := goNativeEvents(t, provider, deltas)
			if len(rust) != 2 || len(got) != 2 {
				t.Fatalf("Go %d Rust %d expected text and reasoning", len(got), len(rust))
			}
			for i, kind := range []string{"textDelta", "reasoningDelta"} {
				if rust[i].Kind != kind || got[i].Kind != kind {
					t.Fatalf("Go %s Rust %s want %s", got[i].Kind, rust[i].Kind, kind)
				}
				checkNativePayload(t, got[i].Payload, rust[i].Payload)
			}
		})
	}
}
