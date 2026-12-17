package transport

import (
	"encoding/json"
	"fmt"
	"testing"
)

func TestHubDeliversAndReplaysEmptyQueuedMessages(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("session", "runtime")
	live, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	hub.Emit("session", "runtime", DriverEvent{Kind: "queuedMessagesChanged", Payload: json.RawMessage(`{"messages":[]}`)}, true)
	check := func(message HubMessage) {
		t.Helper()
		if message.Type != "event" || message.Event.Kind != "queuedMessagesChanged" || string(message.Event.Payload) != `{"messages":[]}` {
			t.Fatalf("queue event changed: %+v", message)
		}
	}
	select {
	case message := <-live.Messages:
		check(message)
	default:
		t.Fatal("live queue event missing")
	}
	replay, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	select {
	case message := <-replay.Messages:
		check(message)
	default:
		t.Fatal("replayed queue event missing")
	}
}

func TestHubSessionFilterIsolatesReplayAndLiveEvents(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	const a, b, runtime = "session-a", "session-b", "runtime"
	hub.BeginRuntime(a, runtime)
	hub.BeginRuntime(b, runtime)
	hub.Emit(a, runtime, DriverEvent{Kind: "textDelta", Payload: json.RawMessage(`1`)}, true)
	hub.Emit(b, runtime, DriverEvent{Kind: "textDelta", Payload: json.RawMessage(`1`)}, true)
	stream, err := hub.Subscribe(Admission{}, a)
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(stream)
	check := func(sequence uint64) {
		t.Helper()
		select {
		case got := <-stream.Messages:
			if got.SessionID != a || got.Sequence != sequence {
				t.Fatalf("unexpected filtered event: %+v", got)
			}
		default:
			t.Fatal("expected filtered event")
		}
		select {
		case got := <-stream.Messages:
			t.Fatalf("unexpected additional event: %+v", got)
		default:
		}
	}
	check(1)
	hub.Emit(b, runtime, DriverEvent{Kind: "textDelta", Payload: json.RawMessage(`2`)}, true)
	hub.Emit(a, runtime, DriverEvent{Kind: "textDelta", Payload: json.RawMessage(`2`)}, true)
	check(2)
}

func TestHubReplayAndRuntimeReplacement(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("s", "r1")
	hub.Emit("s", "r1", DriverEvent{Kind: "one", Payload: json.RawMessage(`{"taskSnapshot":{"x":1},"value":2}`)}, true)
	hub.Emit("s", "r1", DriverEvent{Kind: "delta", Payload: json.RawMessage(`null`)}, false)
	hub.Emit("s", "r1", DriverEvent{Kind: "three", Payload: json.RawMessage(`null`)}, true)
	sub, err := hub.Subscribe(Admission{ResumeFrom: []ReplayCursor{{SessionID: "s", RuntimeID: "r1", Epoch: hub.epoch, Sequence: 1}}}, "")
	if err != nil {
		t.Fatal(err)
	}
	if event := <-sub.Messages; event.Sequence != 3 || event.Event.Kind != "three" {
		t.Fatalf("replay %+v", event)
	}
	stale, err := hub.Subscribe(Admission{ResumeFrom: []ReplayCursor{{SessionID: "s", RuntimeID: "r1", Epoch: "old", Sequence: 99}}}, "")
	if err != nil {
		t.Fatal(err)
	}
	first := <-stale.Messages
	if first.Sequence != 1 || string(first.Event.Payload) != `{"value":2}` {
		t.Fatalf("old epoch or snapshot: %+v", first)
	}
	<-stale.Messages
	hub.BeginRuntime("s", "r2")
	exited := <-sub.Messages
	if exited.Sequence != 4 || exited.Event.Kind != "processExited" {
		t.Fatalf("retirement %+v", exited)
	}
	hub.Emit("s", "r1", DriverEvent{Kind: "late"}, true)
	hub.EndRuntime("s", ptr("r1"))
	hub.Emit("s", "r2", DriverEvent{Kind: "new", Payload: json.RawMessage(`null`)}, true)
	fresh := <-sub.Messages
	if fresh.Sequence != 1 || fresh.RuntimeID != "r2" {
		t.Fatalf("new runtime %+v", fresh)
	}
	replay, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	if got := <-replay.Messages; got.Event.Kind != "new" {
		t.Fatalf("stale journal %+v", got)
	}
	if _, err := hub.Subscribe(Admission{AgentTask: "agent"}, ""); err == nil {
		t.Fatal("agent subscribed")
	}
}
func ptr(value string) *string { return &value }

func TestHubBoundsAndSlowSubscriber(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("s", "r")
	for i := 0; i < maxReplayEvents+3; i++ {
		hub.Emit("s", "r", DriverEvent{Kind: fmt.Sprint(i), Payload: json.RawMessage(`null`)}, true)
	}
	replay, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	if first := <-replay.Messages; first.Sequence != 4 {
		t.Fatalf("first retained sequence %d", first.Sequence)
	}
	hub.Unsubscribe(replay)
	slow, err := hub.Subscribe(Admission{}, "other")
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("other", "runtime")
	for i := 0; i <= maxSubscriberMessages; i++ {
		hub.Emit("other", "runtime", DriverEvent{Kind: "live"}, false)
	}
	select {
	case <-slow.Kicked:
	default:
		t.Fatal("slow subscriber not disconnected")
	}
	if len(slow.Messages) != maxSubscriberMessages {
		t.Fatalf("queue length %d", len(slow.Messages))
	}
}

func TestHubConcurrentSubscribeHasNoReplayLiveGap(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("s", "r")
	done := make(chan struct{})
	go func() {
		defer close(done)
		for i := 0; i < 1000; i++ {
			hub.Emit("s", "r", DriverEvent{Kind: "event", Payload: json.RawMessage(`null`)}, true)
		}
	}()
	sub, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	<-done
	for sequence := uint64(1); sequence <= 1000; sequence++ {
		select {
		case event := <-sub.Messages:
			if event.Sequence != sequence {
				t.Fatalf("got %d, want %d", event.Sequence, sequence)
			}
		default:
			t.Fatalf("missing event %d", sequence)
		}
	}
}

func TestHubTerminalOwnershipAndTargetedEvents(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("terminal", "runtime")
	first, _ := hub.Subscribe(Admission{}, "")
	second, _ := hub.Subscribe(Admission{}, "")
	if !hub.ClaimTerminal("terminal", "runtime", first, []byte("secret")) {
		t.Fatal("claim failed")
	}
	if tail := <-first.Messages; tail.Event.Kind != "terminalOutput" || string(tail.Event.Payload) != `{"data":"c2VjcmV0"}` || tail.Sequence != 1 {
		t.Fatalf("tail: %+v", tail)
	}
	select {
	case event := <-second.Messages:
		t.Fatalf("tail reached other client: %+v", event)
	default:
	}
	hub.Emit("terminal", "runtime", DriverEvent{Kind: "terminalOutput", Payload: json.RawMessage(`{"data":"eA=="}`)}, false)
	if event := <-first.Messages; event.Sequence != 2 {
		t.Fatalf("event: %+v", event)
	}
	select {
	case event := <-second.Messages:
		t.Fatalf("private output leaked: %+v", event)
	default:
	}
	if !hub.ClaimTerminal("terminal", "runtime", second, nil) {
		t.Fatal("reclaim failed")
	}
	hub.Emit("terminal", "runtime", DriverEvent{Kind: "terminalOutput", Payload: json.RawMessage(`null`)}, false)
	if event := <-second.Messages; event.Sequence != 3 {
		t.Fatalf("reclaimed event: %+v", event)
	}
	select {
	case event := <-first.Messages:
		t.Fatalf("old owner received event: %+v", event)
	default:
	}
	const intent = `{"title":"terminal","cwd":"/tmp","command":null}`
	if !hub.EmitTo("terminal", "runtime", DriverEvent{Kind: "bossTerminalIntent", Payload: json.RawMessage(intent)}, first) {
		t.Fatal("target delivery failed")
	}
	if event := <-first.Messages; event.Sequence != 4 || event.Event.Kind != "bossTerminalIntent" || string(event.Event.Payload) != intent {
		t.Fatalf("target: %+v", event)
	}
	select {
	case event := <-second.Messages:
		t.Fatalf("targeted event reached another subscriber: %+v", event)
	default:
	}
	if hub.EmitTo("terminal", "stale-runtime", DriverEvent{Kind: "stale"}, first) {
		t.Fatal("targeted event accepted a stale runtime")
	}
	select {
	case event := <-first.Messages:
		t.Fatalf("stale runtime reached subscriber: %+v", event)
	default:
	}
	replay, _ := hub.Subscribe(Admission{}, "terminal")
	select {
	case event := <-replay.Messages:
		t.Fatalf("private data replayed: %+v", event)
	default:
	}
	hub.Unsubscribe(second)
	hub.Emit("terminal", "runtime", DriverEvent{Kind: "afterDisconnect", Payload: json.RawMessage(`null`)}, false)
	if event := <-first.Messages; event.Sequence != 5 {
		t.Fatalf("ownership not released: %+v", event)
	}
	if hub.EmitTo("terminal", "runtime", DriverEvent{Kind: "lost"}, second) {
		t.Fatal("delivered to disconnected subscriber")
	}
}

func TestHubTerminalOwnerOverflowReleasesOwnership(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("s", "r")
	slow, _ := hub.Subscribe(Admission{}, "")
	other, _ := hub.Subscribe(Admission{}, "")
	if !hub.ClaimTerminal("s", "r", slow, nil) {
		t.Fatal("claim failed")
	}
	for i := 0; i <= maxSubscriberMessages; i++ {
		hub.Emit("s", "r", DriverEvent{Kind: "output"}, false)
	}
	select {
	case <-slow.Kicked:
	default:
		t.Fatal("owner not kicked")
	}
	hub.Emit("s", "r", DriverEvent{Kind: "after"}, false)
	select {
	case event := <-other.Messages:
		if event.Event.Kind != "after" {
			t.Fatalf("%+v", event)
		}
	default:
		t.Fatal("ownership was not released")
	}
}
