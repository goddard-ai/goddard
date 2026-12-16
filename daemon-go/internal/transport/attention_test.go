package transport

import (
	"encoding/json"
	"testing"
)

func TestAttentionRestorationAndResolution(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("s", "r")
	emit := func(kind, id string) {
		payload, _ := json.Marshal(map[string]string{"requestId": id})
		hub.Emit("s", "r", DriverEvent{Kind: kind, Payload: payload}, true)
	}
	emit("permission", "provider-1")
	emit("userInputRequested", "question-1")
	emit("permission", "agent-ask-1")
	for i := 0; i < maxReplayEvents+1; i++ {
		hub.Emit("s", "r", DriverEvent{Kind: "other", Payload: json.RawMessage(`null`)}, true)
	}
	// A cursor beyond the journal simulates a client that missed the old cards.
	target, _ := hub.Subscribe(Admission{ResumeFrom: []ReplayCursor{{SessionID: "s", RuntimeID: "r", Epoch: hub.epoch, Sequence: 10000}}}, "")
	other, _ := hub.Subscribe(Admission{ResumeFrom: []ReplayCursor{{SessionID: "s", RuntimeID: "r", Epoch: hub.epoch, Sequence: 10000}}}, "")
	hub.RestoreAttention("s", "r", target)
	for _, kind := range []string{"permission", "userInputRequested", "permission"} {
		select {
		case event := <-target.Events:
			if event.Event.Kind != kind {
				t.Fatalf("got %+v", event)
			}
		default:
			t.Fatalf("missing %s", kind)
		}
	}
	select {
	case event := <-other.Events:
		t.Fatalf("private restoration leaked: %+v", event)
	default:
	}
	// Ordinary turn completion clears provider cards but preserves daemon requests.
	hub.Emit("s", "r", DriverEvent{Kind: "turnFinished", Payload: json.RawMessage(`null`)}, false)
	<-target.Events
	<-other.Events
	hub.RestoreAttention("s", "r", target)
	if event := <-target.Events; event.Event.Kind != "permission" {
		t.Fatalf("daemon request lost: %+v", event)
	}
	select {
	case event := <-target.Events:
		t.Fatalf("finished card restored: %+v", event)
	default:
	}
	hub.ResolveAttention("s", "agent-ask-1")
	hub.RestoreAttention("s", "r", target)
	select {
	case event := <-target.Events:
		t.Fatalf("resolved card restored: %+v", event)
	default:
	}
	emit("permission", "provider-2")
	<-target.Events
	<-other.Events
	emit("requestSettled", "provider-2")
	<-target.Events
	<-other.Events
	hub.RestoreAttention("s", "r", target)
	select {
	case event := <-target.Events:
		t.Fatalf("settled card restored: %+v", event)
	default:
	}
	emit("permission", "provider-3")
	<-target.Events
	<-other.Events
	hub.BeginRuntime("s", "new")
	<-target.Events
	<-other.Events
	hub.RestoreAttention("s", "new", target)
	select {
	case event := <-target.Events:
		t.Fatalf("old runtime card restored: %+v", event)
	default:
	}
}

func TestDaemonRequestPrefixes(t *testing.T) {
	for _, id := range []string{"agent-ask-1", "agent-rename-1", "agent-archive-1", "plan-finalize-1"} {
		if !isDaemonRequest(id) {
			t.Fatalf("%q not recognized", id)
		}
	}
	if isDaemonRequest("agent-prompt-1") {
		t.Fatal("unrelated request marked daemon-owned")
	}
}
