package storage

import (
	"encoding/json"
	"fmt"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestStableDeltaReplayKeepsOnlyTurnBoundary(t *testing.T) {
	thread := "thread"
	state := StableProjectionState{CodexThread: &thread}
	session := sessionSaveFields(`{"turns":[{"id":"00000000-0000-4000-8000-000000000001","status":"running"}],"messages":[],"transcript_blocks":[]}`)
	page := []json.RawMessage{
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/agentMessage/delta","params":{"threadId":"thread","turnId":"native","itemId":"text","delta":"streamed"}}}}`),
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/reasoning/textDelta","params":{"threadId":"thread","turnId":"native","itemId":"r","contentIndex":0,"delta":"thought"}}}}`),
		json.RawMessage(`{"event":{"kind":"turnDelta","delta":{"method":"item/commandExecution/outputDelta","params":{"threadId":"thread","itemId":"proc-1","delta":"chunk"}}}}`),
		json.RawMessage(`{"event":{"kind":"turnStarted"}}`),
	}
	n := 1
	newID := func() (string, error) { n++; return fmt.Sprintf("00000000-0000-4000-8000-%012d", n), nil }
	var emitted []StableDriverEvent
	_, _, err := projectStablePage(SessionColumns{Provider: "codex"}, session, page, 5, 5000, newID, &state, &emitted, nil)
	if err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("task", "runtime")
	live, err := hub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(live)
	for _, e := range emitted {
		hub.Emit("task", "runtime", transport.DriverEvent{Kind: e.Kind, Payload: e.Payload}, e.Replayable)
	}
	kinds := []string{"textDelta", "reasoningDelta", "backgroundWork", "turnStarted"}
	if len(live.Messages) != len(kinds) {
		t.Fatalf("got %d live events, want %d", len(live.Messages), len(kinds))
	}
	cursor := transport.ReplayCursor{SessionID: "task", RuntimeID: "runtime"}
	for i, kind := range kinds {
		msg := <-live.Messages
		if msg.Event.Kind != kind || msg.Sequence != uint64(i+1) {
			t.Fatalf("event %d: %+v", i, msg)
		}
		switch kind {
		case "textDelta", "reasoningDelta":
			want := `"streamed"`
			if kind == "reasoningDelta" {
				want = `"thought"`
			}
			if string(msg.Event.Payload) != want {
				t.Fatalf("%s payload: %s", kind, msg.Event.Payload)
			}
		case "backgroundWork":
			var work struct{ Type, Delta string }
			if err := json.Unmarshal(msg.Event.Payload, &work); err != nil || work.Type != "outputDelta" || work.Delta != "chunk" {
				t.Fatalf("background delta: %s", msg.Event.Payload)
			}
		}
		cursor.Epoch = msg.Epoch
	}
	resumed, err := hub.Subscribe(transport.Admission{ResumeFrom: []transport.ReplayCursor{cursor}}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(resumed)
	if len(resumed.Messages) != 1 {
		t.Fatalf("got %d replayed events, want 1", len(resumed.Messages))
	}
	if msg := <-resumed.Messages; msg.Event.Kind != "turnStarted" || msg.Sequence != 4 {
		t.Fatalf("wrong replay: %+v", msg)
	}
}
