package transport

import (
	"encoding/json"
	"fmt"
	"testing"
)

func TestTaskViewFilteringAndProjection(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("s", "r")
	legacy, _ := hub.Subscribe(Admission{}, "")
	hidden, _ := hub.Subscribe(Admission{}, "")
	compact, _ := hub.Subscribe(Admission{}, "")
	if !hub.SetTaskView(hidden, "s", TaskViewInterest{Generation: 2}) || !hub.SetTaskView(compact, "s", TaskViewInterest{Generation: 1, Detail: true, Compact: true}) {
		t.Fatal("set interest failed")
	}
	if hub.SetTaskView(hidden, "s", TaskViewInterest{Generation: 1, Detail: true}) {
		t.Fatal("stale generation accepted")
	}
	hub.Emit("s", "r", DriverEvent{Kind: "textDelta", Payload: json.RawMessage(`{"text":"hi"}`)}, false)
	<-legacy.Messages
	<-compact.Messages
	select {
	case v := <-hidden.Messages:
		t.Fatalf("hidden detail: %+v", v)
	default:
	}
	hub.Emit("s", "r", DriverEvent{Kind: "richActivity", Payload: json.RawMessage(`{"tool_name":"shell","title":"run","output":"secret","arguments":"big"}`)}, true)
	full := <-legacy.Messages
	reduced := <-compact.Messages
	if string(full.Event.Payload) == string(reduced.Event.Payload) {
		t.Fatal("compact payload not reduced")
	}
	var fields map[string]any
	if json.Unmarshal(reduced.Event.Payload, &fields) != nil {
		t.Fatal("invalid compact JSON")
	}
	if fields["title"] != "run" || fields["output"] != nil || fields["arguments"] != nil {
		t.Fatalf("compact: %s", reduced.Event.Payload)
	}
	select {
	case v := <-hidden.Messages:
		t.Fatalf("hidden activity: %+v", v)
	default:
	}
	hub.Emit("s", "r", DriverEvent{Kind: "richActivity", Payload: json.RawMessage(`{"tool_name":"boss_summon"}`)}, true)
	<-legacy.Messages
	<-compact.Messages
	<-hidden.Messages
	hub.Emit("s", "r", DriverEvent{Kind: "backgroundWork", Payload: json.RawMessage(`{"type":"upsert","output":"log","items":[{"output":"other"}]}`)}, true)
	<-legacy.Messages
	<-compact.Messages
	event := <-hidden.Messages
	var payload struct {
		Output *string          `json:"output"`
		Items  []map[string]any `json:"items"`
	}
	if err := json.Unmarshal(event.Event.Payload, &payload); err != nil {
		t.Fatal(err)
	}
	if payload.Output != nil || payload.Items[0]["output"] != nil {
		t.Fatalf("hidden output: %s", event.Event.Payload)
	}
	if !hub.NeedsSettlementSnapshot("s") {
		t.Fatal("hidden observer needs settlement")
	}
	hub.Emit("s", "r", DriverEvent{Kind: "turnFinished", Payload: json.RawMessage(`{"success":true,"taskSnapshot":{"messages":["one-shot output"]}}`)}, true)
	l, c, h := <-legacy.Messages, <-compact.Messages, <-hidden.Messages
	for _, e := range []HubMessage{l, c} {
		var o map[string]any
		_ = json.Unmarshal(e.Event.Payload, &o)
		if _, ok := o["taskSnapshot"]; ok {
			t.Fatalf("unexpected snapshot: %s", e.Event.Payload)
		}
	}
	var hobj map[string]any
	_ = json.Unmarshal(h.Event.Payload, &hobj)
	if hobj["taskSnapshot"] == nil {
		t.Fatal("hidden subscriber lost snapshot")
	}
	replay, _ := hub.Subscribe(Admission{}, "s")
	settled := false
	for len(replay.Messages) > 0 {
		event := <-replay.Messages
		settled = settled || event.Event.Kind == "turnFinished"
		var obj map[string]any
		_ = json.Unmarshal(event.Event.Payload, &obj)
		if _, ok := obj["taskSnapshot"]; ok {
			t.Fatal("snapshot replayed")
		}
	}
	if !settled {
		t.Fatal("missing settlement in replay")
	}
	if !hub.SetTaskView(hidden, "s", TaskViewInterest{Detail: true, Generation: 3}) || hub.NeedsSettlementSnapshot("s") {
		t.Fatal("visible observers still require snapshots")
	}
}

func TestTaskViewHiddenTrafficPreservesControls(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("s", "r")
	hidden, _ := hub.Subscribe(Admission{}, "")
	legacy, _ := hub.Subscribe(Admission{}, "")
	expect := func(kind string) DriverEvent {
		t.Helper()
		select {
		case message := <-hidden.Messages:
			if message.Event.Kind != kind {
				t.Fatalf("got %s, want %s", message.Event.Kind, kind)
			}
			return message.Event
		default:
			t.Fatalf("missing %s", kind)
		}
		return DriverEvent{}
	}
	if !hub.SetTaskView(hidden, "s", TaskViewInterest{Generation: 1}) {
		t.Fatal("hide failed")
	}
	delta := DriverEvent{Kind: "textDelta", Payload: json.RawMessage(`"hidden"`)}
	for i := 0; i < 50; i++ {
		hub.Emit("s", "r", delta, false)
	}
	hub.Emit("s", "r", DriverEvent{Kind: "permission", Payload: json.RawMessage(`{"requestId":"ask"}`)}, true)
	expect("permission")
	if len(hidden.Messages) != 0 || len(legacy.Messages) != 51 {
		t.Fatal("incorrect per-client filtering")
	}
	if !hub.SetTaskView(hidden, "s", TaskViewInterest{Generation: 3, Detail: true}) || hub.SetTaskView(hidden, "s", TaskViewInterest{Generation: 2}) {
		t.Fatal("stale hide superseded visible view")
	}
	hub.Emit("s", "r", DriverEvent{Kind: "textDelta", Payload: json.RawMessage(`"visible"`)}, false)
	if string(expect("textDelta").Payload) != `"visible"` {
		t.Fatal("missing visible text")
	}
	if !hub.SetTaskView(hidden, "s", TaskViewInterest{Generation: 4}) {
		t.Fatal("second hide failed")
	}
	hub.Emit("s", "r", DriverEvent{Kind: "reasoningDelta", Payload: delta.Payload}, false)
	finished := DriverEvent{Kind: "turnFinished", Payload: json.RawMessage("null")}
	hub.Emit("s", "r", finished, true)
	expect("turnFinished")
	if len(hidden.Messages) != 0 || hub.active["s"] != "r" {
		t.Fatal("unexpected pending messages or missing runtime")
	}
	for i := 0; i < 50; i++ {
		id := fmt.Sprint(i)
		hub.BeginRuntime(id, id)
		for j := 0; j < 20; j++ {
			hub.Emit(id, id, delta, false)
		}
		hub.Emit(id, id, finished, true)
	}
	if len(hidden.Messages) != 50 {
		t.Fatalf("got %d messages, want 50 completions", len(hidden.Messages))
	}
	for i := 0; i < 50; i++ {
		expect("turnFinished")
	}
	hub.EmitExternal(SequencedEvent{SessionID: "friend", RuntimeID: "peer", Epoch: "origin", Sequence: 1, Event: DriverEvent{Kind: "textDelta", Payload: json.RawMessage(`"friend feed"`)}})
	if string(expect("textDelta").Payload) != `"friend feed"` {
		t.Fatal("missing external text")
	}
}
