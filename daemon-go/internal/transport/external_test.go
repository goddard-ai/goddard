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
	event := <-hidden.Events
	if event.Sequence != 7 || event.Epoch != "peer-epoch" || event.Event.Kind != "textDelta" {
		t.Fatalf("external delivery: %+v", event)
	}
	select {
	case event := <-filtered.Events:
		t.Fatalf("wrong session: %+v", event)
	default:
	}
	// Ephemeral text is delivered live but not retained for late subscribers.
	late, _ := hub.Subscribe(Admission{}, "friend")
	select {
	case event := <-late.Events:
		t.Fatalf("ephemeral replay: %+v", event)
	default:
	}
	emit("one", "connected", 8)
	<-hidden.Events
	<-late.Events
	replay, _ := hub.Subscribe(Admission{}, "friend")
	event = <-replay.Events
	if event.Sequence != 8 || event.Epoch != "peer-epoch" {
		t.Fatalf("replay: %+v", event)
	}
	emit("two", "connected", 1)
	<-hidden.Events
	<-late.Events
	<-replay.Events
	fresh, _ := hub.Subscribe(Admission{}, "friend")
	event = <-fresh.Events
	if event.RuntimeID != "two" || event.Sequence != 1 {
		t.Fatalf("runtime boundary: %+v", event)
	}
	select {
	case event := <-fresh.Events:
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
