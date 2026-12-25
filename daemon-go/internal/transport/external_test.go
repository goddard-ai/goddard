package transport

import (
	"encoding/json"
	"sync"
	"testing"
)

func TestExternalCloseAndEventHaveOneOrder(t *testing.T) {
	for i := 0; i < 2000; i++ {
		hub, err := NewHub()
		if err != nil {
			t.Fatal(err)
		}
		sub, err := hub.Subscribe(Admission{}, "")
		if err != nil {
			t.Fatal(err)
		}
		start := make(chan struct{})
		var done sync.WaitGroup
		done.Add(2)
		go func() {
			defer done.Done()
			<-start
			hub.FriendSessionClosed("friend", false)
		}()
		go func() {
			defer done.Done()
			<-start
			hub.EmitExternal(SequencedEvent{SessionID: "friend", RuntimeID: "peer", Epoch: "origin", Sequence: 1, Event: DriverEvent{Kind: "connected", Payload: json.RawMessage(`null`)}})
		}()
		close(start)
		done.Wait()
		first, second := nextReplay(t, sub), nextReplay(t, sub)
		_, active := hub.active["friend"]
		if first.Type == "event" && second.Type == "friendSessionClosed" && active {
			t.Fatalf("iteration %d: close arrived after event but retained its runtime", i)
		}
		if first.Type == "friendSessionClosed" && second.Type == "event" && !active {
			t.Fatalf("iteration %d: event arrived after close but its runtime was retired", i)
		}
		if first.Type == second.Type || (first.Type != "event" && first.Type != "friendSessionClosed") || (second.Type != "event" && second.Type != "friendSessionClosed") {
			t.Fatalf("iteration %d: unexpected messages: %+v %+v", i, first, second)
		}
		hub.Unsubscribe(sub)
	}
}

func TestExternalReplayUsesOriginEpochAndDetectsMissingEvents(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("local", "own")
	hub.Emit("local", "own", DriverEvent{Kind: "connected", Payload: json.RawMessage(`null`)}, true)
	emit := func(epoch string, sequence uint64, kind string) {
		hub.EmitExternal(SequencedEvent{SessionID: "friend", RuntimeID: "peer", Epoch: epoch, Sequence: sequence, Event: DriverEvent{Kind: kind, Payload: json.RawMessage(`null`)}})
	}
	local := ReplayCursor{SessionID: "local", RuntimeID: "own", Epoch: hub.epoch, Sequence: 1}
	friend := ReplayCursor{SessionID: "friend", RuntimeID: "peer", Epoch: "peer-epoch", Sequence: 1}
	subscribe := func(cursor ReplayCursor) *Subscription {
		t.Helper()
		sub, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: []ReplayCursor{local, cursor}}, "")
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { hub.Unsubscribe(sub) })
		return sub
	}
	emit("peer-epoch", 1, "connected")
	emit("peer-epoch", 2, "notice")
	sub := subscribe(friend)
	if event := nextReplay(t, sub); event.Type != "event" || event.Epoch != "peer-epoch" || event.Sequence != 2 {
		t.Fatalf("wrong origin replay: %+v", event)
	}
	if len(sub.Messages) != 0 {
		t.Fatal("current origin cursor caused an unnecessary gap or duplicate")
	}
	friend.Sequence = 2
	watch := subscribe(friend)
	legacy, err := hub.Subscribe(Admission{ResumeFrom: []ReplayCursor{local, friend}}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(legacy)
	unrelated, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: []ReplayCursor{local}}, "local")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(unrelated)
	emit("peer-epoch", 3, "textDelta") // live-only friend output
	if event := nextReplay(t, watch); event.Type != "event" || event.Sequence != 3 {
		t.Fatalf("live friend output missing: %+v", event)
	}
	if event := nextReplay(t, subscribe(friend)); event.Type != "replayGap" {
		t.Fatalf("missing friend output did not signal a gap: %+v", event)
	}
	friend.Sequence = 3
	if sub := subscribe(friend); len(sub.Messages) != 0 {
		t.Fatal("already applied friend output caused a gap")
	}
	emit("peer-epoch", 5, "notice") // the relay did not receive sequence 4
	if event := nextReplay(t, watch); event.Type != "replayGap" {
		t.Fatalf("live peer gap was not fenced before later output: %+v", event)
	}
	if event := nextReplay(t, watch); event.Type != "event" || event.Sequence != 5 {
		t.Fatalf("later peer output missing: %+v", event)
	}
	for _, sequence := range []uint64{3, 5} {
		if event := nextReplay(t, legacy); event.Type != "event" || event.Sequence != sequence {
			t.Fatalf("legacy friend stream changed: %+v", event)
		}
	}
	if len(unrelated.Messages) != 0 {
		t.Fatal("friend gap leaked into unrelated filtered stream")
	}
	if event := nextReplay(t, subscribe(friend)); event.Type != "replayGap" {
		t.Fatalf("missing peer sequence did not signal a gap: %+v", event)
	}
	emit("new-peer-epoch", 1, "connected")
	if event := nextReplay(t, watch); event.Type != "replayGap" {
		t.Fatalf("peer epoch change did not fence live output: %+v", event)
	}
	if event := nextReplay(t, watch); event.Type != "event" || event.Epoch != "new-peer-epoch" {
		t.Fatalf("new peer epoch event missing: %+v", event)
	}
	if event := nextReplay(t, subscribe(friend)); event.Type != "replayGap" {
		t.Fatalf("changed peer epoch did not signal a gap: %+v", event)
	}
	friend.Epoch, friend.Sequence = "new-peer-epoch", 1
	if sub := subscribe(friend); len(sub.Messages) != 0 {
		t.Fatal("new epoch retained old replay or caused a gap")
	}
	emit("new-peer-epoch", 0, "notice")
	if event := nextReplay(t, subscribe(friend)); event.Type != "replayGap" {
		t.Fatalf("regressing peer sequence did not signal a gap: %+v", event)
	}
	hub.BeginRuntime("friend", "peer") // local ownership can reuse the same IDs
	hub.Emit("friend", "peer", DriverEvent{Kind: "connected", Payload: json.RawMessage(`null`)}, true)
	friend.Epoch, friend.Sequence = hub.epoch, 1
	if sub := subscribe(friend); len(sub.Messages) != 0 {
		t.Fatal("external epoch or uncertainty survived local runtime ownership")
	}
}

func TestExternalEvictedInvalidationRetainsOriginEpoch(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	for sequence := uint64(1); sequence <= maxReplayEvents+1; sequence++ {
		kind := "notice"
		payload := json.RawMessage(`null`)
		if sequence == 1 {
			kind = "historicalTranscriptSnapshot"
			payload = json.RawMessage(`{"large":"snapshot"}`)
		}
		hub.EmitExternal(SequencedEvent{SessionID: "friend", RuntimeID: "peer", Epoch: "peer-epoch", Sequence: sequence, Event: DriverEvent{Kind: kind, Payload: payload}})
		if sequence == 1 && string(hub.journals[eventKey{"friend", "peer"}].events[0].Event.Payload) != "null" {
			t.Fatal("friend history retained a full snapshot")
		}
	}
	sub, err := hub.Subscribe(Admission{HistoricalTranscriptInvalidation: true, ResumeFrom: []ReplayCursor{{SessionID: "friend", RuntimeID: "peer", Epoch: "peer-epoch"}}}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	if event := nextReplay(t, sub); event.Type != "replayGap" {
		t.Fatalf("evicted history did not cause a gap: %+v", event)
	}
	if event := nextReplay(t, sub); event.Event.Kind != "transcriptInvalidated" || event.Epoch != "peer-epoch" || event.Sequence != 1 {
		t.Fatalf("evicted friend marker lost its origin: %+v", event)
	}
}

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
