package transport

import (
	"encoding/json"
	"testing"
)

func TestExternalEventsPreserveOriginAndBypassLocalInterest(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hidden, _ := hub.Subscribe(Admission{}, "")
	filtered, _ := hub.Subscribe(Admission{}, "other")
	if !hub.SetTaskView(hidden, "friend", TaskViewInterest{Generation: 1}) {
		t.Fatal("interest failed")
	}
	emit := func(runtime, kind string, sequence uint64) {
		hub.EmitExternal(SequencedEvent{SessionID: "friend", RuntimeID: runtime, Epoch: "peer-epoch", Sequence: sequence, Event: DriverEvent{Kind: kind, Payload: json.RawMessage(`{"text":"data"}`)}})
	}
	emit("one", "textDelta", 7)
	event := <-hidden.Messages
	if event.Sequence != 7 || event.Epoch != "peer-epoch" || event.Event.Kind != "textDelta" {
		t.Fatalf("external delivery: %+v", event)
	}
	select {
	case event := <-filtered.Messages:
		t.Fatalf("wrong session: %+v", event)
	default:
	}
	// Ephemeral text is delivered live but not retained for late subscribers.
	late, _ := hub.Subscribe(Admission{}, "friend")
	select {
	case event := <-late.Messages:
		t.Fatalf("ephemeral replay: %+v", event)
	default:
	}
	emit("one", "connected", 8)
	<-hidden.Messages
	<-late.Messages
	replay, _ := hub.Subscribe(Admission{}, "friend")
	event = <-replay.Messages
	if event.Sequence != 8 || event.Epoch != "peer-epoch" {
		t.Fatalf("replay: %+v", event)
	}
	emit("two", "connected", 1)
	<-hidden.Messages
	<-late.Messages
	<-replay.Messages
	fresh, _ := hub.Subscribe(Admission{}, "friend")
	event = <-fresh.Messages
	if event.RuntimeID != "two" || event.Sequence != 1 {
		t.Fatalf("runtime boundary: %+v", event)
	}
	select {
	case event := <-fresh.Messages:
		t.Fatalf("old runtime replayed: %+v", event)
	default:
	}
}

func TestExternalReplayClassification(t *testing.T) {
	for _, kind := range []string{"textDelta", "reasoningDelta", "terminalOutput", "terminalExited", "terminalError", "sandboxSetup"} {
		if externalReplayable(DriverEvent{Kind: kind}) {
			t.Fatalf("%s retained", kind)
		}
	}
	if externalReplayable(DriverEvent{Kind: "backgroundWork", Payload: json.RawMessage(`{"type":"outputDelta"}`)}) {
		t.Fatal("output delta retained")
	}
	if !externalReplayable(DriverEvent{Kind: "backgroundWork", Payload: json.RawMessage(`{"type":"upsert"}`)}) {
		t.Fatal("upsert lost")
	}
}

func TestExternalTextAcrossRevocation(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	sub, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	emit := func(sequence uint64, payload string) {
		hub.EmitExternal(SequencedEvent{SessionID: "friend", RuntimeID: "run", Epoch: "peer", Sequence: sequence,
			Event: DriverEvent{Kind: "textDelta", Payload: json.RawMessage(payload)}})
	}
	emit(7, `"hi"`)
	hub.FriendSessionClosed("friend", true)
	emit(8, `"late"`)
	if len(sub.Messages) != 3 {
		t.Fatalf("expected two deltas and one close, got %d messages", len(sub.Messages))
	}
	first, closed, last := <-sub.Messages, <-sub.Messages, <-sub.Messages
	if first.SessionID != "friend" || first.Sequence != 7 || string(first.Event.Payload) != `"hi"` ||
		closed.Type != "friendSessionClosed" || closed.SessionID != "friend" || !closed.Revoked ||
		last.SessionID != "friend" || last.Sequence != 8 || string(last.Event.Payload) != `"late"` {
		t.Fatalf("unexpected friend stream: %+v %+v %+v", first, closed, last)
	}
}

func TestExternalCloseSharesOrderedQueue(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	all, _ := hub.Subscribe(Admission{}, "")
	filtered, _ := hub.Subscribe(Admission{}, "friend")
	event := SequencedEvent{SessionID: "friend", RuntimeID: "run", Epoch: "peer", Sequence: 7, Event: DriverEvent{Kind: "connected", Payload: json.RawMessage(`null`)}}
	hub.EmitExternal(event)
	hub.FriendSessionClosed("friend", true)
	event.Sequence = 8
	hub.EmitExternal(event)
	first, closed, last := <-all.Messages, <-all.Messages, <-all.Messages
	if first.Type != "event" || first.Sequence != 7 || closed.Type != "friendSessionClosed" || closed.SessionID != "friend" || !closed.Revoked || last.Type != "event" || last.Sequence != 8 {
		t.Fatalf("wrong ordering: %+v %+v %+v", first, closed, last)
	}
	encoded, err := json.Marshal(closed)
	if err != nil || string(encoded) != `{"type":"friendSessionClosed","sessionId":"friend","revoked":true}` {
		t.Fatalf("control wire: %s %v", encoded, err)
	}
	encoded, err = json.Marshal(first)
	if err != nil {
		t.Fatal(err)
	}
	var shape map[string]any
	if err = json.Unmarshal(encoded, &shape); err != nil || shape["type"] != "event" || shape["sessionId"] != "friend" {
		t.Fatalf("event wire: %s %v", encoded, err)
	}
	if (<-filtered.Messages).Sequence != 7 || (<-filtered.Messages).Sequence != 8 {
		t.Fatal("filtered stream did not retain events")
	}
	select {
	case message := <-filtered.Messages:
		t.Fatalf("filtered stream received control: %+v", message)
	default:
	}
	late, _ := hub.Subscribe(Admission{}, "friend")
	replayed := <-late.Messages
	if replayed.Sequence != 8 {
		t.Fatalf("old journal survived close: %+v", replayed)
	}
	select {
	case message := <-late.Messages:
		t.Fatalf("unexpected replay: %+v", message)
	default:
	}
}

func TestExternalCloseKicksFullSubscriber(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	sub, _ := hub.Subscribe(Admission{}, "")
	hub.BeginRuntime("busy", "r")
	for i := 0; i < maxSubscriberMessages; i++ {
		hub.Emit("busy", "r", DriverEvent{Kind: "delta"}, false)
	}
	hub.FriendSessionClosed("friend", false)
	select {
	case <-sub.Kicked:
	default:
		t.Fatal("full subscriber was not kicked")
	}
}
