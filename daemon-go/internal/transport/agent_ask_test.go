package transport

import (
	"encoding/json"
	"errors"
	"sync"
	"testing"
	"time"
)

func TestAgentAskOrdersPublicationSettlementAndRetirement(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("task", "runtime")
	sub, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	questions := json.RawMessage(`[{"id":"q","question":"Choose"}]`)
	if _, err = hub.ParkAgentAsk("task", "runtime", "agent-ask-1", questions); err == nil {
		t.Fatal("parked without a working turn")
	}
	hub.Emit("task", "runtime", DriverEvent{Kind: "turnStarted", Payload: json.RawMessage(`{}`)}, true)
	<-sub.Messages
	result, err := hub.ParkAgentAsk("task", "runtime", "agent-ask-1", questions)
	if err != nil {
		t.Fatal(err)
	}
	opened := <-sub.Messages
	if opened.Event.Kind != "userInputRequested" || string(opened.Event.Payload) != `{"questions":[{"id":"q","question":"Choose"}],"requestId":"agent-ask-1"}` {
		t.Fatalf("opened: %+v", opened)
	}
	if _, err = hub.ParkAgentAsk("task", "runtime", "agent-ask-2", questions); err == nil {
		t.Fatal("second ask replaced the first")
	}
	if hub.ResolveAgentAsk("task", "other", "agent-ask-1", json.RawMessage(`{"type":"cancelled"}`)) || hub.ResolveAgentAsk("task", "runtime", "agent-ask-old", json.RawMessage(`{"type":"cancelled"}`)) {
		t.Fatal("wrong owner or request settled the ask")
	}
	answer := json.RawMessage(`{"type":"answers","answers":[]}`)
	if !hub.ResolveAgentAsk("task", "runtime", "agent-ask-1", answer) || hub.ResolveAgentAsk("task", "runtime", "agent-ask-1", answer) {
		t.Fatal("answer was not consumed exactly once")
	}
	settled := <-sub.Messages
	if settled.Event.Kind != "requestSettled" || settled.Sequence <= opened.Sequence || string(<-result) != string(answer) {
		t.Fatalf("settlement: %+v", settled)
	}
	result, err = hub.ParkAgentAsk("task", "runtime", "agent-ask-2", questions)
	if err != nil {
		t.Fatal(err)
	}
	<-sub.Messages
	hub.BeginRuntime("task", "replacement")
	if string(<-result) != `{"type":"cancelled"}` {
		t.Fatal("runtime replacement did not cancel the parked ask")
	}
	if _, err = hub.ParkAgentAsk("task", "replacement", "agent-ask-3", questions); err == nil {
		t.Fatal("replacement inherited a stale working turn")
	}
}

func TestAgentAskAnswerRacesTurnCompletion(t *testing.T) {
	for i := 0; i < 100; i++ {
		hub, err := NewHub()
		if err != nil {
			t.Fatal(err)
		}
		hub.BeginRuntime("task", "runtime")
		hub.Emit("task", "runtime", DriverEvent{Kind: "turnStarted", Payload: json.RawMessage(`{}`)}, true)
		result, err := hub.ParkAgentAsk("task", "runtime", "agent-ask-1", json.RawMessage(`[]`))
		if err != nil {
			t.Fatal(err)
		}
		var wg sync.WaitGroup
		wg.Add(2)
		go func() {
			defer wg.Done()
			hub.ResolveAgentAsk("task", "runtime", "agent-ask-1", json.RawMessage(`{"type":"answers","answers":[]}`))
		}()
		go func() {
			defer wg.Done()
			hub.Emit("task", "runtime", DriverEvent{Kind: "turnFinished", Payload: json.RawMessage(`{}`)}, true)
		}()
		wg.Wait()
		outcome := string(<-result)
		if outcome != `{"type":"answers","answers":[]}` && outcome != `{"type":"cancelled"}` {
			t.Fatalf("unexpected outcome %s", outcome)
		}
		if hub.ResolveAgentAsk("task", "runtime", "agent-ask-1", json.RawMessage(`{"type":"cancelled"}`)) {
			t.Fatal("settled ask remained registered")
		}
	}
}

func TestRecoveredWorkingTurnCannotOverwriteNewerHubEvent(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("task", "runtime")
	working, sequence, active := hub.AgentTurnObservation("task", "runtime")
	if !active || working {
		t.Fatal("unexpected initial turn state")
	}
	hub.Emit("task", "runtime", DriverEvent{Kind: "turnFinished", Payload: json.RawMessage(`{}`)}, true)
	hub.Emit("task", "runtime", DriverEvent{Kind: "turnStarted", Payload: json.RawMessage(`{}`)}, true)
	if _, err := hub.ParkVerifiedAgentAsk("task", "runtime", "agent-ask-1", json.RawMessage(`[]`), sequence); err == nil {
		t.Fatal("stale observation admitted a question into a newer turn")
	}
	_, sequence, _ = hub.AgentTurnObservation("task", "runtime")
	if _, err = hub.ParkVerifiedAgentAsk("task", "runtime", "agent-ask-1", json.RawMessage(`[]`), sequence); err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("task", "replacement")
	if _, err := hub.ParkVerifiedAgentAsk("task", "runtime", "agent-ask-2", json.RawMessage(`[]`), sequence); err == nil {
		t.Fatal("retired runtime restored")
	}
	hub.BeginRuntime("other", "reused")
	_, oldStamp, _ := hub.AgentTurnObservation("other", "reused")
	runtime := "reused"
	hub.EndRuntime("other", &runtime)
	hub.BeginRuntime("other", "reused")
	if _, err := hub.ParkVerifiedAgentAsk("other", "reused", "agent-ask-3", json.RawMessage(`[]`), oldStamp); err == nil {
		t.Fatal("old incarnation restored after runtime identity reuse")
	}
}

func TestDurableAgentAskTurnEndDuringCommitDoesNotBlock(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("task", "runtime")
	_, stamp, _ := hub.AgentTurnObservation("task", "runtime")
	completion := make(chan error, 1)
	result, err := hub.ParkDurableAgentAsk("task", "runtime", "agent-ask-1", json.RawMessage(`[]`), stamp, completion)
	if err != nil {
		t.Fatal(err)
	}
	resolved, reply := hub.ResolveAgentAskForReply("task", "runtime", "agent-ask-1", json.RawMessage(`{"type":"cancelled"}`))
	if !resolved || reply == nil {
		t.Fatal("question did not resolve")
	}
	<-result
	hub.Emit("task", "runtime", DriverEvent{Kind: "turnFinished", Payload: json.RawMessage(`{}`)}, true)
	completion <- nil
	if err := <-reply; err != nil {
		t.Fatal(err)
	}
}

func TestDurableAgentAskTurnEndDuringIntentCancelsWaiter(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("task", "runtime")
	_, stamp, _ := hub.AgentTurnObservation("task", "runtime")
	completion := make(chan error, 1)
	result, err := hub.ParkDurableAgentAsk("task", "runtime", "agent-ask-1", json.RawMessage(`[]`), stamp, completion)
	if err != nil {
		t.Fatal(err)
	}
	claim, durable, found := hub.ClaimAgentAskReply("task", "runtime", "agent-ask-1")
	if !found || !durable {
		t.Fatal("durable question not claimed")
	}
	hub.Emit("task", "runtime", DriverEvent{Kind: "turnFinished", Payload: json.RawMessage(`{}`)}, true)
	if got := <-result; string(got) != `{"type":"cancelled"}` {
		t.Fatalf("turn retirement: %s", got)
	}
	if ok, _ := hub.CompleteAgentAskReply(claim, json.RawMessage(`{"type":"cancelled"}`)); ok {
		t.Fatal("retired card accepted answer")
	}
}

func TestDurableAgentAskClaimCanAbortOrCancel(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("task", "runtime")
	_, stamp, _ := hub.AgentTurnObservation("task", "runtime")
	result, err := hub.ParkDurableAgentAsk("task", "runtime", "agent-ask-1", json.RawMessage(`[]`), stamp, make(chan error, 1))
	if err != nil {
		t.Fatal(err)
	}
	claim, durable, found := hub.ClaimAgentAskReply("task", "runtime", "agent-ask-1")
	if !found || !durable {
		t.Fatal("claim failed")
	}
	hub.AbortAgentAskReply(claim)
	claim, durable, found = hub.ClaimAgentAskReply("task", "runtime", "agent-ask-1")
	if !found || !durable {
		t.Fatal("claim did not release")
	}
	if !hub.CancelClaimedAgentAsk("task", "runtime", "agent-ask-1") {
		t.Fatal("claimed waiter not cancelled")
	}
	if got := <-result; string(got) != `{"type":"cancelled"}` {
		t.Fatalf("cancelled waiter: %s", got)
	}
	if ok, _ := hub.CompleteAgentAskReply(claim, json.RawMessage(`{"type":"cancelled"}`)); ok {
		t.Fatal("cancelled claim delivered")
	}
}

func TestRecoveredAnswerSettlesOnlyAfterDurableCompletion(t *testing.T) {
	for _, tc := range []struct {
		name    string
		failure bool
		retire  bool
	}{
		{name: "committed"},
		{name: "failed", failure: true},
		{name: "replaced runtime", retire: true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			hub, err := NewHub()
			if err != nil {
				t.Fatal(err)
			}
			hub.BeginRuntime("task", "runtime")
			sub, err := hub.Subscribe(Admission{}, "")
			if err != nil {
				t.Fatal(err)
			}
			defer hub.Unsubscribe(sub)
			_, stamp, _ := hub.AgentTurnObservation("task", "runtime")
			completion := make(chan error, 1)
			result, err := hub.ResumeAnsweredAgentAsk("task", "runtime", "agent-ask-1", json.RawMessage(`{"type":"cancelled"}`), stamp, completion)
			if err != nil || string(<-result) != `{"type":"cancelled"}` {
				t.Fatalf("saved answer: %v", err)
			}
			if len(sub.Messages) != 0 {
				t.Fatal("reopened or settled before completion")
			}
			if tc.retire {
				hub.BeginRuntime("task", "replacement")
				if event := <-sub.Messages; event.Event.Kind != "processExited" {
					t.Fatalf("runtime replacement: %+v", event)
				}
			}
			if tc.failure {
				completion <- errors.New("write failed")
			} else {
				completion <- nil
			}
			if !tc.failure && !tc.retire {
				select {
				case event := <-sub.Messages:
					if event.Event.Kind != "requestSettled" || string(event.Event.Payload) != `{"requestId":"agent-ask-1"}` {
						t.Fatalf("settlement: %+v", event)
					}
				case <-time.After(time.Second):
					t.Fatal("committed answer did not settle")
				}
			} else {
				select {
				case event := <-sub.Messages:
					t.Fatalf("invalid settlement: %+v", event)
				case <-time.After(30 * time.Millisecond):
				}
			}
		})
	}
}
