package transport

import (
	"encoding/json"
	"fmt"
	"testing"
)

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
	if event := <-sub.Events; event.Sequence != 3 || event.Event.Kind != "three" {
		t.Fatalf("replay %+v", event)
	}
	stale, err := hub.Subscribe(Admission{ResumeFrom: []ReplayCursor{{SessionID: "s", RuntimeID: "r1", Epoch: "old", Sequence: 99}}}, "")
	if err != nil {
		t.Fatal(err)
	}
	first := <-stale.Events
	if first.Sequence != 1 || string(first.Event.Payload) != `{"value":2}` {
		t.Fatalf("old epoch or snapshot: %+v", first)
	}
	<-stale.Events
	hub.BeginRuntime("s", "r2")
	exited := <-sub.Events
	if exited.Sequence != 4 || exited.Event.Kind != "processExited" {
		t.Fatalf("retirement %+v", exited)
	}
	hub.Emit("s", "r1", DriverEvent{Kind: "late"}, true)
	hub.EndRuntime("s", ptr("r1"))
	hub.Emit("s", "r2", DriverEvent{Kind: "new", Payload: json.RawMessage(`null`)}, true)
	fresh := <-sub.Events
	if fresh.Sequence != 1 || fresh.RuntimeID != "r2" {
		t.Fatalf("new runtime %+v", fresh)
	}
	replay, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	if got := <-replay.Events; got.Event.Kind != "new" {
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
	if first := <-replay.Events; first.Sequence != 4 {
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
	if len(slow.Events) != maxSubscriberMessages {
		t.Fatalf("queue length %d", len(slow.Events))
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
		case event := <-sub.Events:
			if event.Sequence != sequence {
				t.Fatalf("got %d, want %d", event.Sequence, sequence)
			}
		default:
			t.Fatalf("missing event %d", sequence)
		}
	}
}
