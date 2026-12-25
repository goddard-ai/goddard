package transport

import (
	"encoding/json"
	"fmt"
	"testing"
)

func TestTaskViewSnapshotReportsFailedDelivery(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("s", "r")
	filtered, err := hub.Subscribe(Admission{}, "other")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(filtered)
	if hub.SetTaskViewAndSend(filtered, "s", "r", TaskViewInterest{Generation: 1, Detail: true}, DriverEvent{Kind: "taskViewWindow", Payload: json.RawMessage(`{}`)}) {
		t.Fatal("snapshot reported delivery to a filtered subscriber")
	}
	full, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	for i := 0; i < maxSubscriberMessages; i++ {
		hub.subscribers[full.id].messages <- HubMessage{Type: "test"}
	}
	if hub.SetTaskViewAndSend(full, "s", "r", TaskViewInterest{Generation: 1, Detail: true}, DriverEvent{Kind: "taskViewWindow", Payload: json.RawMessage(`{}`)}) {
		t.Fatal("snapshot reported delivery after subscriber overflow")
	}
	select {
	case <-full.Kicked:
	default:
		t.Fatal("overflow did not disconnect subscriber")
	}
}

func TestTaskViewFilteringAndProjection(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("s", "r")
	legacy, _ := hub.Subscribe(Admission{}, "")
	hidden, _ := hub.Subscribe(Admission{}, "")
	compact, _ := hub.Subscribe(Admission{}, "")
	capable, _ := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true}, "")
	if gap := nextReplay(t, capable); gap.Type != "replayGap" {
		t.Fatalf("fresh capable subscriber missed resync signal: %s", gap.Type)
	}
	if !hub.SetTaskView(capable, "s", TaskViewInterest{Generation: 1, Detail: true, Compact: true}) {
		t.Fatal("set capable interest failed")
	}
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
	for len(capable.Messages) > 0 {
		<-capable.Messages
	}
	// Retain only a bounded marker for capable reconnecting viewers.
	hub.Emit("s", "r", DriverEvent{Kind: "historicalTranscriptSnapshot", Payload: json.RawMessage(`{"session":{"id":"s"},"detail":true,"settle":false}`)}, true)
	if event := <-legacy.Messages; event.Event.Kind != "taskViewSnapshot" {
		t.Fatalf("legacy viewer missed refresh: %+v", event)
	}
	if event := <-compact.Messages; event.Event.Kind != "taskViewSnapshot" {
		t.Fatalf("detail viewer missed refresh: %+v", event)
	}
	capableRefresh := <-capable.Messages
	if capableRefresh.Event.Kind != "transcriptInvalidated" || string(capableRefresh.Event.Payload) != "null" {
		t.Fatalf("capable viewer did not receive bounded invalidation: %+v", capableRefresh)
	}
	select {
	case event := <-hidden.Messages:
		t.Fatalf("hidden viewer received full refresh: %+v", event)
	default:
	}
	if !hub.SetTaskViewAndSend(hidden, "s", "r", TaskViewInterest{Generation: 3}, DriverEvent{Kind: "taskViewSnapshot", Payload: json.RawMessage(`{"session":{"id":"s"},"detail":false,"settle":false}`)}) {
		t.Fatal("targeted hidden snapshot was rejected")
	}
	if event := <-hidden.Messages; event.Event.Kind != "taskViewSnapshot" {
		t.Fatalf("targeted hidden snapshot was lost: %+v", event)
	}
	replay, _ := hub.Subscribe(Admission{}, "s")
	settled := false
	for len(replay.Messages) > 0 {
		event := <-replay.Messages
		if event.Event.Kind == "historicalTranscriptSnapshot" || event.Event.Kind == "taskViewSnapshot" || event.Event.Kind == "transcriptInvalidated" {
			t.Fatalf("historical refresh was replayed: %+v", event)
		}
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
	resumed, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: []ReplayCursor{{SessionID: "s", RuntimeID: "r", Epoch: hub.epoch, Sequence: capableRefresh.Sequence - 1}}}, "s")
	if err != nil {
		t.Fatal(err)
	}
	if gap := <-resumed.Messages; gap.Type != "replayGap" {
		t.Fatalf("missed targeted snapshot did not signal a replay gap: %+v", gap)
	}
	select {
	case event := <-resumed.Messages:
		if event.Event.Kind != "transcriptInvalidated" || string(event.Event.Payload) != "null" || event.Sequence != capableRefresh.Sequence {
			t.Fatalf("replayed historical marker: %+v", event)
		}
	default:
		t.Fatal("reconnecting capable viewer missed historical invalidation")
	}
	if !hub.ClaimTerminal("s", "r", capable, nil) {
		t.Fatal("terminal ownership failed")
	}
	hub.Emit("s", "r", DriverEvent{Kind: "historicalTranscriptSnapshot", Payload: json.RawMessage(`{"session":{"id":"s"},"detail":true,"settle":false}`)}, false)
	if event := <-capable.Messages; event.Event.Kind != "transcriptInvalidated" || string(event.Event.Payload) != "null" {
		t.Fatalf("terminal owner did not receive bounded invalidation: %+v", event)
	}
	hub.ReleaseTerminal("s")
	if !hub.SetTaskView(hidden, "s", TaskViewInterest{Detail: true, Generation: 4}) || hub.NeedsSettlementSnapshot("s") {
		t.Fatal("visible observers still require snapshots")
	}
}

func TestHistoricalInvalidationBoundsPayload(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("s", "r")
	subscriber, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(subscriber)
	if gap := nextReplay(t, subscriber); gap.Type != "replayGap" {
		t.Fatalf("fresh capable subscriber missed resync signal: %s", gap.Type)
	}
	entries := make([]map[string]any, 700)
	for i := range entries {
		entries[i] = map[string]any{"messageId": "00000000-0000-4000-8000-000000000001", "turnId": "00000000-0000-4000-8000-000000000002", "inserted": false}
	}
	payload, err := json.Marshal(map[string]any{"session": map[string]any{"messages": []string{"private output"}}, "transcriptRevision": 42, "historicalUpdates": entries})
	if err != nil {
		t.Fatal(err)
	}
	hub.Emit("s", "r", DriverEvent{Kind: "historicalTranscriptSnapshot", Payload: payload}, false)
	event := <-subscriber.Messages
	if event.Event.Kind != "transcriptInvalidated" || string(event.Event.Payload) != "null" {
		t.Fatalf("oversized invalidation was not reduced to a marker: kind=%s bytes=%d", event.Event.Kind, len(event.Event.Payload))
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

func TestTaskViewSettlementTargetsOnlyCurrentSubscriberGeneration(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("task", "runtime")
	first, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(first)
	second, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(second)
	if !hub.SetTaskView(first, "task", TaskViewInterest{Generation: 2, Detail: true}) || !hub.SetTaskView(second, "task", TaskViewInterest{Generation: 1, Detail: true}) {
		t.Fatal("view rejected")
	}
	event := DriverEvent{Kind: "requestSettled", Payload: json.RawMessage(`{"requestId":"agent-ask-1"}`)}
	if hub.EmitTaskViewControl(first, "task", "runtime", 1, event) || hub.EmitTaskViewControl(first, "task", "retired", 2, event) {
		t.Fatal("stale view or runtime accepted")
	}
	if !hub.EmitTaskViewControl(first, "task", "runtime", 2, event) {
		t.Fatal("current view rejected")
	}
	select {
	case got := <-first.Messages:
		if got.Event.Kind != "requestSettled" {
			t.Fatalf("wrong event: %+v", got)
		}
	default:
		t.Fatal("settlement not delivered")
	}
	select {
	case got := <-second.Messages:
		t.Fatalf("settlement leaked to other subscriber: %+v", got)
	default:
	}
}
