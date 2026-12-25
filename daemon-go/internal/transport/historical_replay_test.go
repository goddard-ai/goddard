package transport

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

func replayOverflowHub(t *testing.T) *Hub {
	t.Helper()
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	const runtime = "00000000-0000-4000-8000-000000000099"
	for task := 0; task < maxSubscriberMessages/maxReplayEvents+1; task++ {
		session := fmt.Sprintf("00000000-0000-4000-8000-%012d", task+1)
		hub.BeginRuntime(session, runtime)
		for i := 0; i < maxReplayEvents; i++ {
			hub.Emit(session, runtime, DriverEvent{Kind: "queuedMessagesChanged", Payload: json.RawMessage(`{"messages":[]}`)}, true)
		}
	}
	return hub
}

func activeReplayCursors(hub *Hub) []ReplayCursor {
	cursors := make([]ReplayCursor, 0, len(hub.active))
	for session, runtime := range hub.active {
		cursors = append(cursors, ReplayCursor{SessionID: session, RuntimeID: runtime, Epoch: hub.epoch})
	}
	return cursors
}

func nextReplay(t *testing.T, subscription *Subscription) HubMessage {
	t.Helper()
	select {
	case item := <-subscription.Messages:
		return item
	default:
		t.Fatal("expected queued replay message")
		return HubMessage{}
	}
}

func TestFreshHistoricalSubscriberMustResynchronize(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	capable, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(capable)
	select {
	case item := <-capable.Messages:
		if item.Type != "replayGap" {
			t.Fatalf("expected initial resync, got %s", item.Type)
		}
	default:
		t.Fatal("fresh subscriber could retain stale views without a resync")
	}
	legacy, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(legacy)
	if len(legacy.Messages) != 0 {
		t.Fatal("legacy subscriber received a new control")
	}
}

func TestMissingActiveRuntimeCursorRequiresResynchronization(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("first", "runtime-a")
	hub.BeginRuntime("second", "runtime-b")
	cursor := ReplayCursor{SessionID: "first", RuntimeID: "runtime-a", Epoch: hub.epoch}
	all, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: []ReplayCursor{cursor}}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(all)
	select {
	case item := <-all.Messages:
		if item.Type != "replayGap" {
			t.Fatalf("missing task cursor did not require resync: %s", item.Type)
		}
	default:
		t.Fatal("missing task cursor did not signal resync")
	}
	filtered, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: []ReplayCursor{cursor}}, "first")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(filtered)
	if len(filtered.Messages) != 0 {
		t.Fatal("unrelated task triggered filtered resync")
	}
}

func TestFutureReplayCursorRequiresResynchronization(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("session", "runtime")
	hub.Emit("session", "runtime", DriverEvent{Kind: "queuedMessagesChanged", Payload: json.RawMessage(`{"messages":[]}`)}, true)
	cursor := ReplayCursor{SessionID: "session", RuntimeID: "runtime", Epoch: hub.epoch, Sequence: 2}
	sub, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: []ReplayCursor{cursor}}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	if item := nextReplay(t, sub); item.Type != "replayGap" {
		t.Fatalf("future cursor did not require resynchronization: %+v", item)
	}
	cursor.Sequence = 1
	current, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: []ReplayCursor{cursor}}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(current)
	if len(current.Messages) != 0 {
		t.Fatal("current cursor incorrectly required resynchronization")
	}
}

func TestHistoricalSubscriberSeesReplayGapBeforeTruncatedReplay(t *testing.T) {
	hub := replayOverflowHub(t)
	capable, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: activeReplayCursors(hub)}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(capable)
	if first := nextReplay(t, capable); first.Type != "replayGap" {
		t.Fatalf("truncated replay did not start with a gap signal: %s", first.Type)
	}
	if next := nextReplay(t, capable); next.Type != "event" {
		t.Fatalf("expected retained replay after gap signal, got %s", next.Type)
	}
	legacy, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(legacy)
	if first := nextReplay(t, legacy); first.Type != "event" {
		t.Fatalf("legacy subscriber received a new control: %s", first.Type)
	}
	filtered, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: activeReplayCursors(hub)}, "00000000-0000-4000-8000-000000000001")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(filtered)
	if first := nextReplay(t, filtered); first.Type != "event" {
		t.Fatalf("filtered replay incorrectly reported a gap: %s", first.Type)
	}
}

func TestReplayGapTracksEvictedInvalidationsAtCapacity(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	const runtime = "00000000-0000-4000-8000-000000000099"
	const firstSession = "00000000-0000-4000-8000-000000000001"
	for task := 0; task < maxSubscriberMessages/maxReplayEvents; task++ {
		session := fmt.Sprintf("00000000-0000-4000-8000-%012d", task+1)
		hub.BeginRuntime(session, runtime)
		if task == 0 {
			hub.Emit(session, runtime, DriverEvent{Kind: "historicalTranscriptSnapshot", Payload: json.RawMessage(`{"session":{}}`)}, false)
		}
		for i := 0; i < maxReplayEvents; i++ {
			hub.Emit(session, runtime, DriverEvent{Kind: "queuedMessagesChanged", Payload: json.RawMessage(`{"messages":[]}`)}, true)
		}
	}
	needsMarker, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: activeReplayCursors(hub)}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(needsMarker)
	if first := nextReplay(t, needsMarker); first.Type != "replayGap" {
		t.Fatalf("evicted marker exceeded capacity without a gap signal: %s", first.Type)
	}
	cursors := activeReplayCursors(hub)
	for i := range cursors {
		if cursors[i].SessionID == firstSession {
			cursors[i].Sequence = 1
		}
	}
	acknowledged, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: cursors}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(acknowledged)
	if first := nextReplay(t, acknowledged); first.Type != "event" {
		t.Fatalf("exactly fitting replay reported a gap: %s", first.Type)
	}
}

func TestReplayGapReportsEvictedControlEvents(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	const session, runtime = "session", "runtime"
	hub.BeginRuntime(session, runtime)
	for i := 0; i < maxReplayEvents+1; i++ {
		hub.Emit(session, runtime, DriverEvent{Kind: "queuedMessagesChanged", Payload: json.RawMessage(`{"messages":[]}`)}, true)
	}
	missed, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: activeReplayCursors(hub)}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(missed)
	if first := nextReplay(t, missed); first.Type != "replayGap" {
		t.Fatalf("evicted replay event did not signal a gap: %s", first.Type)
	}
	if next := nextReplay(t, missed); next.Type != "event" || next.Sequence != 2 {
		t.Fatalf("unexpected replay after gap: %s %d", next.Type, next.Sequence)
	}
	current, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: []ReplayCursor{{SessionID: session, RuntimeID: runtime, Epoch: hub.epoch, Sequence: 1}}}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(current)
	if first := nextReplay(t, current); first.Type != "event" || first.Sequence != 2 {
		t.Fatalf("acknowledged rollover incorrectly signaled a gap: %s %d", first.Type, first.Sequence)
	}
}

func TestReplayGapReportsNonReplayableState(t *testing.T) {
	for _, tc := range []struct {
		name       string
		event      DriverEvent
		replayable bool
	}{
		{"live text", DriverEvent{Kind: "textDelta", Payload: json.RawMessage(`"later text"`)}, false},
		{"stripped snapshot", DriverEvent{Kind: "turnFinished", Payload: json.RawMessage(`{"success":true,"taskSnapshot":{"messages":["not replayed"]}}`)}, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			hub, err := NewHub()
			if err != nil {
				t.Fatal(err)
			}
			const session, runtime = "session", "runtime"
			hub.BeginRuntime(session, runtime)
			hub.Emit(session, runtime, DriverEvent{Kind: "connected", Payload: json.RawMessage("null")}, true)
			hub.Emit(session, runtime, tc.event, tc.replayable)
			hub.Emit(session, runtime, DriverEvent{Kind: "queuedMessagesChanged", Payload: json.RawMessage(`{"messages":[]}`)}, true)
			resume := func(sequence uint64) *Subscription {
				t.Helper()
				sub, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: []ReplayCursor{{SessionID: session, RuntimeID: runtime, Epoch: hub.epoch, Sequence: sequence}}}, "")
				if err != nil {
					t.Fatal(err)
				}
				t.Cleanup(func() { hub.Unsubscribe(sub) })
				return sub
			}
			missed := resume(1)
			if first := nextReplay(t, missed); first.Type != "replayGap" {
				t.Fatalf("missing state did not trigger resync: %s", first.Type)
			}
			current := resume(2)
			if first := nextReplay(t, current); first.Type != "event" || first.Sequence != 3 {
				t.Fatalf("acknowledged event incorrectly triggered resync: %s %d", first.Type, first.Sequence)
			}
		})
	}
}

func TestReplayGapReportsMissedTargetedEvents(t *testing.T) {
	for _, tc := range []struct {
		name string
		send func(*Hub, *Subscription) bool
	}{
		{"task view", func(h *Hub, s *Subscription) bool {
			return h.SetTaskViewAndSend(s, "session", "runtime", TaskViewInterest{Generation: 1, Detail: true}, DriverEvent{Kind: "taskViewSnapshot", Payload: json.RawMessage(`{"session":{}}`)})
		}},
		{"restored attention", func(h *Hub, s *Subscription) bool {
			return h.EmitTo("session", "runtime", DriverEvent{Kind: "permission", Payload: json.RawMessage(`{}`)}, s)
		}},
		{"terminal tail", func(h *Hub, s *Subscription) bool {
			return h.ClaimTerminal("session", "runtime", s, []byte("output"))
		}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			hub, err := NewHub()
			if err != nil {
				t.Fatal(err)
			}
			hub.BeginRuntime("session", "runtime")
			cursor := ReplayCursor{SessionID: "session", RuntimeID: "runtime", Epoch: hub.epoch}
			target, err := hub.Subscribe(Admission{ResumeFrom: []ReplayCursor{cursor}}, "")
			if err != nil {
				t.Fatal(err)
			}
			if !tc.send(hub, target) {
				t.Fatal("targeted delivery failed")
			}
			item := nextReplay(t, target)
			if item.Type != "event" || item.Sequence != 1 {
				t.Fatalf("unexpected targeted event: %+v", item)
			}
			hub.Unsubscribe(target)
			missed, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: []ReplayCursor{cursor}}, "")
			if err != nil {
				t.Fatal(err)
			}
			if item := nextReplay(t, missed); item.Type != "replayGap" {
				t.Fatalf("missed targeted event did not signal a gap: %+v", item)
			}
			hub.Unsubscribe(missed)
			cursor.Sequence = 1
			acknowledged, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: []ReplayCursor{cursor}}, "")
			if err != nil {
				t.Fatal(err)
			}
			defer hub.Unsubscribe(acknowledged)
			if len(acknowledged.Messages) != 0 {
				t.Fatal("acknowledged targeted event incorrectly signaled a gap")
			}
		})
	}
}

func TestReplayGapReportsRetiredRuntimeAndChangedDaemonEpoch(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	const session, oldRuntime, newRuntime = "session", "old-runtime", "new-runtime"
	hub.BeginRuntime(session, oldRuntime)
	old := ReplayCursor{SessionID: session, RuntimeID: oldRuntime, Epoch: hub.epoch, Sequence: 7}
	oldRuntimeID := oldRuntime
	hub.EndRuntime(session, &oldRuntimeID)
	checkGap := func(cursor ReplayCursor) {
		t.Helper()
		sub, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: []ReplayCursor{cursor}}, "")
		if err != nil {
			t.Fatal(err)
		}
		defer hub.Unsubscribe(sub)
		select {
		case item := <-sub.Messages:
			if item.Type != "replayGap" {
				t.Fatalf("expected replay gap, got %s", item.Type)
			}
		default:
			t.Fatal("missing replay gap after losing cursor authority")
		}
	}
	checkGap(old)
	hub.BeginRuntime(session, newRuntime)
	checkGap(old)
	checkGap(ReplayCursor{SessionID: session, RuntimeID: newRuntime, Epoch: "old-daemon", Sequence: 7})
	hub.BeginRuntime("different-session", "another-runtime")
	filtered, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: []ReplayCursor{old, {SessionID: "different-session", RuntimeID: "another-runtime", Epoch: hub.epoch}}}, "different-session")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(filtered)
	if len(filtered.Messages) != 0 {
		t.Fatal("another task's retired cursor triggered filtered resync")
	}
}

func TestReplayGapSignalIsFirstOverWebSocket(t *testing.T) {
	hub := replayOverflowHub(t)
	backend := &connectionBackend{hub: hub}
	dispatcher := &Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: backend}
	connection := &ExperimentalConnection{Dispatcher: dispatcher, Runtime: NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&Server{ProtocolVersion: 21, PrimaryToken: "test-token", Capabilities: HelloCapabilities{DaemonVersion: "test"}, Pair: func(context.Context, string) PairDecision { return PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	conn, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
	if err := conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "test-token", "clientId": "00000000-0000-4000-8000-000000000001", "historicalTranscriptInvalidation": true, "resumeFrom": activeReplayCursors(hub)}); err != nil {
		t.Fatal(err)
	}
	var frame struct {
		Type string `json:"type"`
	}
	if err := conn.ReadJSON(&frame); err != nil || frame.Type != "hello" {
		t.Fatalf("hello: %s %v", frame.Type, err)
	}
	if err := conn.ReadJSON(&frame); err != nil || frame.Type != "replayGap" {
		t.Fatalf("missing replay-gap signal: %s %v", frame.Type, err)
	}
}

func TestHistoricalInvalidationSurvivesJournalEviction(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	const session, runtime = "session", "runtime"
	hub.BeginRuntime(session, runtime)
	hub.Emit(session, runtime, DriverEvent{Kind: "connected", Payload: json.RawMessage("null")}, true)
	hub.Emit(session, runtime, DriverEvent{Kind: "historicalTranscriptSnapshot", Payload: json.RawMessage(`{"session":{"messages":["private"]}}`)}, false)
	for i := 0; i < maxReplayEvents; i++ {
		hub.Emit(session, runtime, DriverEvent{Kind: "queuedMessagesChanged", Payload: json.RawMessage(`{"messages":[]}`)}, true)
	}
	resume := func(sequence uint64, capable bool) *Subscription {
		t.Helper()
		sub, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: capable, ResumeFrom: []ReplayCursor{{SessionID: session, RuntimeID: runtime, Epoch: hub.epoch, Sequence: sequence}}}, "")
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { hub.Unsubscribe(sub) })
		return sub
	}
	capable := resume(1, true)
	if gap := nextReplay(t, capable); gap.Type != "replayGap" {
		t.Fatalf("rolled-over replay did not signal a gap: %s", gap.Type)
	}
	marker := nextReplay(t, capable)
	if marker.Event.Kind != "transcriptInvalidated" || string(marker.Event.Payload) != "null" || marker.Sequence != 2 {
		t.Fatalf("missing evicted invalidation: kind=%s seq=%d", marker.Event.Kind, marker.Sequence)
	}
	for sequence := uint64(3); sequence < 3+maxReplayEvents; sequence++ {
		item := nextReplay(t, capable)
		if item.Event.Kind != "queuedMessagesChanged" || item.Sequence != sequence {
			t.Fatalf("replay order: kind=%s seq=%d, want %d", item.Event.Kind, item.Sequence, sequence)
		}
	}
	if len(capable.Messages) != 0 {
		t.Fatal("unexpected duplicate replay")
	}
	current := resume(2, true)
	if item := nextReplay(t, current); item.Event.Kind != "queuedMessagesChanged" || item.Sequence != 3 {
		t.Fatalf("already acknowledged invalidation was replayed: %s %d", item.Event.Kind, item.Sequence)
	}
	stale, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: []ReplayCursor{{SessionID: session, RuntimeID: runtime, Epoch: "stale", Sequence: ^uint64(0)}}}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(stale)
	if item := nextReplay(t, stale); item.Type != "replayGap" {
		t.Fatalf("old epoch hid replay gap: %s", item.Type)
	}
	legacy := resume(1, false)
	if item := nextReplay(t, legacy); item.Event.Kind != "queuedMessagesChanged" || item.Sequence != 3 {
		t.Fatalf("legacy subscriber received an invalidation: %s %d", item.Event.Kind, item.Sequence)
	}
	hub.BeginRuntime(session, "replacement")
	hub.Emit(session, "replacement", DriverEvent{Kind: "connected", Payload: json.RawMessage("null")}, true)
	replaced := resume(1, true)
	if gap := nextReplay(t, replaced); gap.Type != "replayGap" {
		t.Fatalf("runtime replacement did not signal a gap: %s", gap.Type)
	}
	if item := nextReplay(t, replaced); item.RuntimeID != "replacement" || item.Event.Kind != "connected" {
		t.Fatalf("retired runtime left a replay marker: %s %s", item.RuntimeID, item.Event.Kind)
	}
	if len(replaced.Messages) != 0 {
		t.Fatal("retired runtime retained replay state")
	}
}

func TestEvictedAndRetainedHistoricalInvalidationsStayOrdered(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	const session, runtime = "session", "runtime"
	hub.BeginRuntime(session, runtime)
	mark := func() {
		hub.Emit(session, runtime, DriverEvent{Kind: "historicalTranscriptSnapshot", Payload: json.RawMessage(`{"session":{"messages":["private"]}}`)}, false)
	}
	fill := func(count int) {
		for i := 0; i < count; i++ {
			hub.Emit(session, runtime, DriverEvent{Kind: "queuedMessagesChanged", Payload: json.RawMessage(`{"messages":[]}`)}, true)
		}
	}
	mark() // Sequence 1, later evicted.
	fill(maxReplayEvents)
	mark() // A newer marker stays in the journal.
	sub, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: activeReplayCursors(hub)}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	if gap := nextReplay(t, sub); gap.Type != "replayGap" {
		t.Fatalf("rolled-over replay did not signal a gap: %s", gap.Type)
	}
	first := nextReplay(t, sub)
	if first.Event.Kind != "transcriptInvalidated" || first.Sequence != 1 {
		t.Fatalf("missing first invalidation: %s %d", first.Event.Kind, first.Sequence)
	}
	last := first.Sequence
	var markers int
	for len(sub.Messages) > 0 {
		item := nextReplay(t, sub)
		if item.Sequence <= last {
			t.Fatalf("replay is out of order: %d after %d", item.Sequence, last)
		}
		last = item.Sequence
		if item.Event.Kind == "transcriptInvalidated" {
			markers++
			if string(item.Event.Payload) != "null" {
				t.Fatal("replay exposed historical content")
			}
		}
	}
	if markers != 1 || last != uint64(maxReplayEvents+2) {
		t.Fatalf("expected one retained invalidation; markers=%d last=%d", markers, last)
	}
	hub.Unsubscribe(sub)
	fill(maxReplayEvents) // Evict the newer marker too.
	resumed, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: []ReplayCursor{{SessionID: session, RuntimeID: runtime, Epoch: hub.epoch, Sequence: 1}}}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(resumed)
	if gap := nextReplay(t, resumed); gap.Type != "replayGap" {
		t.Fatalf("rolled-over replay did not signal a gap: %s", gap.Type)
	}
	if item := nextReplay(t, resumed); item.Event.Kind != "transcriptInvalidated" || item.Sequence != uint64(maxReplayEvents+2) {
		t.Fatalf("latest evicted invalidation missing: %s %d", item.Event.Kind, item.Sequence)
	}
}

func TestEvictedHistoricalInvalidationReplaysOverWebSocket(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	const session = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	hub.BeginRuntime(session, runtime)
	hub.Emit(session, runtime, DriverEvent{Kind: "connected", Payload: json.RawMessage("null")}, true)
	hub.Emit(session, runtime, DriverEvent{Kind: "historicalTranscriptSnapshot", Payload: json.RawMessage(`{"session":{"messages":["private"]}}`)}, false)
	for i := 0; i < maxReplayEvents; i++ {
		hub.Emit(session, runtime, DriverEvent{Kind: "queuedMessagesChanged", Payload: json.RawMessage(`{"messages":[]}`)}, true)
	}
	backend := &connectionBackend{hub: hub}
	dispatcher := &Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: backend}
	connection := &ExperimentalConnection{Dispatcher: dispatcher, Runtime: NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&Server{ProtocolVersion: 21, PrimaryToken: "test-token", Capabilities: HelloCapabilities{DaemonVersion: "test"}, Pair: func(context.Context, string) PairDecision { return PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	conn, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
	if err := conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "test-token", "clientId": session, "historicalTranscriptInvalidation": true, "resumeFrom": []ReplayCursor{{SessionID: session, RuntimeID: runtime, Epoch: hub.epoch, Sequence: 1}}}); err != nil {
		t.Fatal(err)
	}
	var hello struct {
		Type string `json:"type"`
	}
	if err := conn.ReadJSON(&hello); err != nil || hello.Type != "hello" {
		t.Fatalf("hello: %s %v", hello.Type, err)
	}
	var frame struct {
		Type     string      `json:"type"`
		Sequence uint64      `json:"sequence"`
		Event    DriverEvent `json:"event"`
	}
	if err := conn.ReadJSON(&frame); err != nil || frame.Type != "replayGap" {
		t.Fatalf("missing replay-gap signal: %s %v", frame.Type, err)
	}
	if err := conn.ReadJSON(&frame); err != nil || frame.Type != "event" || frame.Sequence != 2 || frame.Event.Kind != "transcriptInvalidated" || string(frame.Event.Payload) != "null" {
		t.Fatalf("missing replay invalidation: kind=%s seq=%d err=%v", frame.Event.Kind, frame.Sequence, err)
	}
	if err := conn.ReadJSON(&frame); err != nil || frame.Sequence != 3 || frame.Event.Kind != "queuedMessagesChanged" {
		t.Fatalf("later replay did not follow invalidation: kind=%s seq=%d err=%v", frame.Event.Kind, frame.Sequence, err)
	}
}
