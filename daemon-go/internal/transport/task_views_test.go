package transport

import (
	"encoding/json"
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
	hub.Emit("s", "r", DriverEvent{Kind: "finished", Payload: json.RawMessage(`{"taskSnapshot":{"text":"complete"},"done":true}`)}, true)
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
	for len(replay.Messages) > 0 {
		event := <-replay.Messages
		var obj map[string]any
		_ = json.Unmarshal(event.Event.Payload, &obj)
		if _, ok := obj["taskSnapshot"]; ok {
			t.Fatal("snapshot replayed")
		}
	}
}
