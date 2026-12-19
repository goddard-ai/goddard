package transport

import (
	"bytes"
	"encoding/json"
	"os"
	"os/exec"
	"reflect"
	"testing"
)

// Pin the inputs independently of Rust's serializer. The Rust client must
// accept the complete Go message and recover the same typed driver event.
func TestDriverWireThroughHubMatchesRust(t *testing.T) {
	binary := os.Getenv("GODDARD_DRIVER_WIRE_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_DRIVER_WIRE_ORACLE to the Rust driver wire oracle")
	}
	queue, err := os.ReadFile("../../../crates/waku-protocol/tests/fixtures/queued-agent-event.json")
	if err != nil {
		t.Fatal(err)
	}
	var queued DriverEvent
	if err := json.Unmarshal(queue, &queued); err != nil {
		t.Fatal(err)
	}
	if queued.Kind != "queuedMessagesChanged" {
		t.Fatalf("unexpected queue fixture kind %q", queued.Kind)
	}
	cases := []struct {
		kind, payload string
		// Older clients omit fields. Check both the literal input on the wire
		// and the defaults after Rust decodes and serializes it again.
		legacyDefaults string
	}{
		{"connected", "null", ""},
		{"agentPresetSelected", `"reviewer"`, ""},
		{"agentPresetSelected", "null", ""},
		{"autoTitleUpdated", `"Review changes"`, ""},
		{"availableCommands", `[{"name":"share"},{"name":"test","description":"Run tests"}]`, ""},
		{"availableCommands", `[]`, ""},
		{"turnStarted", "null", ""},
		{"turnParked", "null", ""},
		{"turnCancelled", "null", ""},
		{"transcriptMessage", `{"id":"00000000-0000-4000-8000-000000000007","turn_id":null,"role":"user","content":"Review changes","created_at":123,"streaming":false}`, ""},
		{"textDelta", `"café"`, ""},
		{"reasoningDelta", `"理由"`, ""},
		{"activity", `{"id":"read","kind":"fileRead","title":"Read","detail":null,"complete":true}`, ""},
		{"richActivity", `{"id":"00000000-0000-4000-8000-000000000008","source_id":null,"kind":"tool","title":"Read notes","detail":null,"complete":true,"failed":false}`, ""},
		{"backgroundWork", `{"type":"reconcileLive","items":[]}`, ""},
		{"usageUpdated", `{"contextTokens":512,"contextWindow":8192}`, ""},
		{"planUsageUpdated", `{"planLabel":"Example","windows":[]}`, ""},
		{"computerUseUpdated", `{"target":null,"phase":"awaitingApproval","visible":true,"imageUrl":null}`, ""},
		{"projectMap", `{"state":"ready","indexedFiles":27}`, ""},
		{"localizedNotice", `{"message":"Notice","i18n":{"key":"example.notice","args":{"name":"Example"}}}`, ""},
		{"error", `"Provider unavailable"`, ""},
		{"processExited", "null", ""},
		{"goalUpdated", `{"objective":"Ship the feature","status":"usageLimited","tokenBudget":50000,"tokensUsed":12500,"timeUsedSeconds":90}`, ""},
		{"goalUpdated", "null", ""},
		{"sandboxSetup", `{"state":"buildingToolchain","toolchain":"node@lts"}`, ""},
		{"sandboxSetup", `{"state":"ready"}`, ""},
		{"queuedMessagesChanged", string(queued.Payload), ""},
		{"queuedMessagesChanged", `{"messages":[]}`, ""},
		{"configActivated", `{"generation":2,"revision":7,"boundary":"nextTurn","provider":"codex","model":"gpt-5.5","reasoningEffort":"high"}`, ""},
		{"requestSettled", `{"requestId":"agent-rename-abc"}`, ""},
		{"userInputRequested", `{"requestId":"request-1","questions":[{"id":"deployment","header":"Environment","question":"Where should this deploy?","options":[{"label":"Preview","description":"Create a preview deployment"}],"multiSelect":false}]}`, ""},
		{"localizedError", `{"message":"Amp stopped receiving the prompt","i18n":{"key":"errors.provider_receive_prompt","args":{"provider":"Amp"}}}`, ""},
		{"permission", `{"requestId":"per_1","title":"npm test","titleI18n":null,"detail":"The agent asks for permission","detailI18n":{"key":"permission.agent_asks_for_permission"},"options":[]}`, ""},
		{"permission", `{"requestId":"per_2","title":"rm -rf *","detail":"The agent asks for permission","options":[]}`, `{"titleI18n":null,"detailI18n":null}`},
		{"turnFinished", `{"success":false,"summary":"The agent ran out of context","summaryI18n":{"key":"session.agent_ran_out_of_context"}}`, ""},
		{"steerRejected", `{"message":"keep going","submissionId":null,"reason":"Claude has no active turn","reasonI18n":{"key":"errors.provider_no_active_turn","args":{"provider":"Claude"}},"hidden":false}`, ""},
		{"steerRejected", `{"message":"go","reason":"nope"}`, `{"submissionId":null,"reasonI18n":null,"hidden":false}`},
		{"steerAccepted", `{"message":"context","submissionId":"00000000-0000-4000-8000-000000000005","sentByTask":null,"hidden":true,"reportTrigger":null}`, ""},
		{"steerRejected", `{"message":"context","submissionId":null,"reason":"turn ended","reasonI18n":null,"hidden":true}`, ""},
		{"steerAccepted", `{"message":"go"}`, `{"submissionId":null,"sentByTask":null,"hidden":false,"reportTrigger":null}`},
		{"promptSubmitted", `{"message":"report","turnId":"00000000-0000-4000-8000-000000000001","messageId":"00000000-0000-4000-8000-000000000002","sentByTask":"00000000-0000-4000-8000-000000000003","hidden":true,"reportTrigger":{"eventId":"00000000-0000-4000-8000-000000000002","employee":"00000000-0000-4000-8000-000000000003","employeeName":"Dorothea","jobTitle":"Deliverable annotations","kind":"finished","boundary":"opening"},"referenceContext":{"projectRoot":"/employee-project","worktree":"/employee-worktree"}}`, ""},
		{"promptSubmitted", `{"message":"go","turnId":"00000000-0000-4000-8000-000000000001","messageId":"00000000-0000-4000-8000-000000000002"}`, `{"sentByTask":null,"hidden":false,"reportTrigger":null,"referenceContext":null}`},
	}
	var events []DriverEvent
	for _, tc := range cases {
		events = append(events, DriverEvent{Kind: tc.kind, Payload: json.RawMessage(tc.payload)})
	}
	oracle := func(mode string, input any, count int) []DriverEvent {
		t.Helper()
		raw, err := json.Marshal(input)
		if err != nil {
			t.Fatal(err)
		}
		cmd := exec.CommandContext(t.Context(), binary, mode)
		cmd.Stdin = bytes.NewReader(raw)
		out, err := cmd.CombinedOutput()
		if err != nil {
			t.Fatalf("Rust %s: %v: %s", mode, err, out)
		}
		var restored []DriverEvent
		if err := json.Unmarshal(out, &restored); err != nil {
			t.Fatal(err)
		}
		if len(restored) != count {
			t.Fatalf("Rust returned %d events, expected %d", len(restored), count)
		}
		return restored
	}
	canonical := oracle("events", events, len(events))
	const session = "10000000-0000-4000-8000-000000000001"
	const runtime = "20000000-0000-4000-8000-000000000002"
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime(session, runtime)
	subscribe := func() *Subscription {
		sub, err := hub.Subscribe(Admission{}, "")
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { hub.Unsubscribe(sub) })
		return sub
	}
	live := subscribe()
	for i, event := range events {
		var want, got any
		if err := json.Unmarshal(event.Payload, &want); err != nil {
			t.Fatal(err)
		}
		if defaults := cases[i].legacyDefaults; defaults != "" {
			fields := want.(map[string]any)
			if err := json.Unmarshal([]byte(defaults), &fields); err != nil {
				t.Fatal(err)
			}
		}
		if err := json.Unmarshal(canonical[i].Payload, &got); err != nil {
			t.Fatal(err)
		}
		if event.Kind != canonical[i].Kind || !reflect.DeepEqual(want, got) {
			t.Errorf("case %d %s: expected %v, Rust returned %s", i, event.Kind, want, canonical[i].Payload)
		}
		// Use the actual Rust serialization for current messages. Legacy
		// messages must reach clients with their original omissions intact.
		if cases[i].legacyDefaults == "" {
			events[i] = canonical[i]
		}
		hub.Emit(session, runtime, events[i], true)
	}
	var epoch string
	check := func(sub *Subscription, sent, expected []DriverEvent, offset int) {
		t.Helper()
		var messages []HubMessage
		for i, event := range sent {
			select {
			case msg := <-sub.Messages:
				if epoch == "" {
					epoch = msg.Epoch
				}
				if msg.Epoch == "" || msg.Epoch != epoch || msg.Sequence != uint64(offset+i+1) ||
					msg.SessionID != session || msg.RuntimeID != runtime || msg.Type != "event" ||
					!reflect.DeepEqual(msg.Event, event) {
					t.Fatalf("unexpected message %d: %+v", i, msg)
				}
				messages = append(messages, msg)
			default:
				t.Fatalf("missing event %d %s", i, event.Kind)
			}
		}
		if len(sub.Messages) != 0 {
			t.Fatal("unexpected additional events")
		}
		restored := oracle("messages", messages, len(expected))
		for i, got := range restored {
			if !reflect.DeepEqual(got, expected[i]) {
				t.Errorf("case %d: Rust decoded %+v, expected %+v", i, got, expected[i])
			}
		}
	}
	check(live, events, canonical, 0)
	peer := subscribe()
	check(peer, events, canonical, 0)

	// Connection-local snapshots and terminal requests must not be
	// broadcast or added to the replay journal.
	targeted := oracle("targeted", session, 2)
	if targeted[0].Kind != "taskViewSnapshot" || targeted[1].Kind != "bossTerminalIntent" {
		t.Fatal("unexpected targeted event kinds")
	}
	for _, event := range targeted {
		if !hub.EmitTo(session, runtime, event, live) {
			t.Fatalf("could not deliver %s", event.Kind)
		}
	}
	check(live, targeted, targeted, len(events))
	if len(peer.Messages) != 0 {
		t.Fatal("peer received a targeted event")
	}
	check(subscribe(), events, canonical, 0)
}
