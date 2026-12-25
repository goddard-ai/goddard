package transport

import (
	"encoding/json"
	"fmt"
	"sync"
	"testing"
)

func TestRecoveryStateRejectsProviderCacheMismatch(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("s", "r")
	target, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(target)
	if !hub.SetTaskView(target, "s", TaskViewInterest{Generation: 1, Detail: true, Recovery: true}) {
		t.Fatal("view rejected")
	}
	permission := DriverEvent{Kind: "permission", Payload: json.RawMessage(`{"requestId":"p","title":"Approve"}`)}
	hub.Emit("s", "r", permission, false)
	<-target.Messages
	if hub.RestoreRecoveryStateMatchingProviders("s", "r", 1, target, nil, false) {
		t.Fatal("stale cached permission accepted")
	}
	if len(target.Messages) != 0 {
		t.Fatal("mismatched recovery emitted controls")
	}
	if !hub.RestoreRecoveryStateMatchingProviders("s", "r", 1, target, []DriverEvent{permission}, false) {
		t.Fatal("matching permission rejected")
	}
	<-target.Messages
	hub.Emit("s", "r", DriverEvent{Kind: "requestSettled", Payload: json.RawMessage(`{"requestId":"p"}`)}, false)
	<-target.Messages
	if hub.RestoreRecoveryStateMatchingProviders("s", "r", 1, target, []DriverEvent{permission}, false) {
		t.Fatal("settled cached permission restored")
	}
	if !hub.RestoreRecoveryStateMatchingProviders("s", "r", 1, target, nil, false) {
		t.Fatal("empty provider state rejected")
	}
}

func TestProviderResetPrecedesRestoredControls(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("s", "r")
	target, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(target)
	if !hub.SetTaskView(target, "s", TaskViewInterest{Generation: 6, Detail: true, Recovery: true}) {
		t.Fatal("legacy view rejected")
	}
	if hub.RestoreRecoveryStateMatchingProviders("s", "r", 6, target, nil, true) {
		t.Fatal("reset sent to a view that did not request it")
	}
	if !hub.SetTaskView(target, "s", TaskViewInterest{Generation: 7, Detail: true, Recovery: true, ProviderReset: true}) {
		t.Fatal("view rejected")
	}
	permission := DriverEvent{Kind: "permission", Payload: json.RawMessage(`{"requestId":"p","title":"Approve"}`)}
	agent := DriverEvent{Kind: "userInputRequested", Payload: json.RawMessage(`{"requestId":"agent-ask-1","questions":[]}`)}
	hub.Emit("s", "r", permission, false)
	hub.Emit("s", "r", agent, false)
	<-target.Messages
	<-target.Messages
	if hub.RestoreRecoveryStateMatchingProviders("s", "r", 7, target, nil, true) {
		t.Fatal("mismatched snapshot accepted")
	}
	if len(target.Messages) != 0 {
		t.Fatal("mismatch sent a reset")
	}
	if !hub.RestoreRecoveryStateMatchingProviders("s", "r", 7, target, []DriverEvent{permission}, true) {
		t.Fatal("matching snapshot rejected")
	}
	reset := <-target.Messages
	if reset.Event.Kind != "taskViewProviderReset" || string(reset.Event.Payload) != `{"permission":{"requestId":"p","title":"Approve"},"question":null,"viewGeneration":7}` {
		t.Fatalf("reset: %+v", reset)
	}
	if event := <-target.Messages; event.Event.Kind != "userInputRequested" {
		t.Fatalf("restored daemon control: %+v", event)
	}
	// A provider question must travel inside the fenced reset.
	hub.Emit("s", "r", DriverEvent{Kind: "requestSettled", Payload: json.RawMessage(`{"requestId":"agent-ask-1"}`)}, false)
	<-target.Messages
	question := DriverEvent{Kind: "userInputRequested", Payload: json.RawMessage(`{"requestId":"q","questions":[{"id":"one","header":"Decision","question":"Continue?","options":[],"multiSelect":false}]}`)}
	hub.Emit("s", "r", question, false)
	<-target.Messages
	if !hub.RestoreRecoveryStateMatchingProviders("s", "r", 7, target, []DriverEvent{permission, question}, true) {
		t.Fatal("provider question snapshot rejected")
	}
	reset = <-target.Messages
	if string(reset.Event.Payload) != `{"permission":{"requestId":"p","title":"Approve"},"question":{"requestId":"q","questions":[{"id":"one","header":"Decision","question":"Continue?","options":[],"multiSelect":false}]},"viewGeneration":7}` {
		t.Fatalf("provider question reset: %+v", reset)
	}
	if len(target.Messages) != 0 {
		t.Fatal("provider controls sent outside reset")
	}
}

func TestRecoverySeparatesAgentAndProviderQuestions(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("s", "r")
	target, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(target)
	if !hub.SetTaskView(target, "s", TaskViewInterest{Generation: 1, Detail: true, Recovery: true}) {
		t.Fatal("view rejected")
	}
	agent := DriverEvent{Kind: "userInputRequested", Payload: json.RawMessage(`{"requestId":"agent-ask-1","questions":[{"question":"Continue?"}]}`)}
	provider := DriverEvent{Kind: "userInputRequested", Payload: json.RawMessage(`{"requestId":"provider-1","questions":[{"question":"Which?"}]}`)}
	hub.Emit("s", "r", agent, false)
	<-target.Messages
	if !hub.RestoreRecoveryStateMatchingProviders("s", "r", 1, target, nil, false) {
		t.Fatal("agent-owned question was mistaken for a provider question")
	}
	if event := <-target.Messages; event.Event.Kind != agent.Kind || string(event.Event.Payload) != string(agent.Payload) {
		t.Fatalf("agent question not restored: %+v", event)
	}
	hub.Emit("s", "r", provider, false)
	<-target.Messages
	if hub.RestoreRecoveryStateMatchingProviders("s", "r", 1, target, []DriverEvent{provider}, false) {
		t.Fatal("recovery hid an unresolved agent question behind a provider question")
	}
	hub.Emit("s", "r", DriverEvent{Kind: "requestSettled", Payload: json.RawMessage(`{"requestId":"agent-ask-1"}`)}, false)
	<-target.Messages
	if !hub.RestoreRecoveryStateMatchingProviders("s", "r", 1, target, []DriverEvent{provider}, false) {
		t.Fatal("settled agent question still blocked provider recovery")
	}
	<-target.Messages
	// If the daemon question arrived last, settling it must reveal the
	// still-pending provider question rather than strand recovery forever.
	hub.Emit("s", "r", agent, false)
	<-target.Messages
	hub.Emit("s", "r", DriverEvent{Kind: "requestSettled", Payload: json.RawMessage(`{"requestId":"agent-ask-1"}`)}, false)
	<-target.Messages
	if !hub.RestoreRecoveryStateMatchingProviders("s", "r", 1, target, []DriverEvent{provider}, false) {
		t.Fatal("hidden provider question remained inaccessible after agent settlement")
	}
	if event := <-target.Messages; string(event.Event.Payload) != string(provider.Payload) {
		t.Fatalf("wrong question restored: %+v", event)
	}
}

func TestAgentQuestionResponseDoesNotClearReplacement(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("s", "r")
	target, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(target)
	if !hub.SetTaskView(target, "s", TaskViewInterest{Generation: 1, Detail: true, Recovery: true}) {
		t.Fatal("view rejected")
	}
	first := DriverEvent{Kind: "userInputRequested", Payload: json.RawMessage(`{"requestId":"agent-ask-1","questions":[{"question":"Old"}]}`)}
	next := DriverEvent{Kind: "userInputRequested", Payload: json.RawMessage(`{"requestId":"agent-ask-1","questions":[{"question":"New"}]}`)}
	hub.Emit("s", "r", first, false)
	<-target.Messages
	captured := hub.captureAttention("s", "r", "agent-ask-1")
	hub.Emit("s", "r", next, false)
	<-target.Messages
	hub.resolveCapturedAttention(captured)
	if !hub.RestoreRecoveryStateMatchingProviders("s", "r", 1, target, nil, false) {
		t.Fatal("replacement question blocked")
	}
	if event := <-target.Messages; string(event.Event.Payload) != string(next.Payload) {
		t.Fatalf("replacement question lost: %+v", event)
	}
}

func TestRecoveryStateCannotCompleteSupersededView(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("s", "r")
	target, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(target)
	if !hub.SetTaskView(target, "s", TaskViewInterest{Generation: 1, Detail: true, Recovery: true}) {
		t.Fatal("initial view rejected")
	}
	if !hub.RestoreRecoveryState("s", "r", 1, target) {
		t.Fatal("initial recovery rejected")
	}
	if !hub.SetTaskView(target, "s", TaskViewInterest{Generation: 2, Detail: false}) {
		t.Fatal("replacement view rejected")
	}
	complete := DriverEvent{Kind: "taskViewRecoveryComplete", Payload: json.RawMessage(`{"viewGeneration":1}`)}
	if hub.RestoreRecoveryState("s", "r", 1, target) || hub.CompleteRecovery("s", "r", 1, target, complete) {
		t.Fatal("superseded recovery accepted")
	}
	select {
	case event := <-target.Messages:
		t.Fatalf("superseded recovery sent event: %+v", event)
	default:
	}
	if !hub.SetTaskView(target, "s", TaskViewInterest{Generation: 3, Detail: true, Recovery: true}) {
		t.Fatal("new recovery rejected")
	}
	complete.Payload = json.RawMessage(`{"viewGeneration":3}`)
	if !hub.RestoreRecoveryState("s", "r", 3, target) || !hub.CompleteRecovery("s", "r", 3, target, complete) {
		t.Fatal("current recovery rejected")
	}
	if event := <-target.Messages; event.Event.Kind != "taskViewRecoveryComplete" {
		t.Fatalf("completion: %+v", event)
	}
}

func TestRecoveryStateOrdersConcurrentSettlementsAndUpdates(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime("s", "r")
	target, err := hub.Subscribe(Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(target)
	for i := 1; i <= 300; i++ {
		if !hub.SetTaskView(target, "s", TaskViewInterest{Generation: uint64(i), Detail: true, Recovery: true}) {
			t.Fatal("view rejected")
		}
		hub.Emit("s", "r", DriverEvent{Kind: "permission", Payload: json.RawMessage(`{"requestId":"p"}`)}, false)
		<-target.Messages
		start := make(chan struct{})
		var wg sync.WaitGroup
		wg.Add(2)
		go func() { defer wg.Done(); <-start; hub.RestoreRecoveryState("s", "r", uint64(i), target) }()
		go func() {
			defer wg.Done()
			<-start
			hub.Emit("s", "r", DriverEvent{Kind: "requestSettled", Payload: json.RawMessage(`{"requestId":"p"}`)}, false)
		}()
		close(start)
		wg.Wait()
		settled := false
		for len(target.Messages) > 0 {
			event := <-target.Messages
			if event.Event.Kind == "requestSettled" {
				settled = true
			}
			if settled && event.Event.Kind == "permission" {
				t.Fatal("settled permission was restored afterward")
			}
		}
	}
	for i := 301; i <= 600; i++ {
		if !hub.SetTaskView(target, "s", TaskViewInterest{Generation: uint64(i), Detail: true, Recovery: true}) {
			t.Fatal("view rejected")
		}
		background := func(title string) DriverEvent {
			return DriverEvent{Kind: "backgroundWork", Payload: json.RawMessage(fmt.Sprintf(`{"type":"upsert","key":{"kind":"process","providerId":"p"},"title":%q,"status":"running","startedAtMs":1,"updatedAtMs":2,"output":"","outputTruncated":false,"background":true,"canStop":true}`, title))}
		}
		hub.Emit("s", "r", background("old"), false)
		<-target.Messages
		start := make(chan struct{})
		var wg sync.WaitGroup
		wg.Add(2)
		go func() { defer wg.Done(); <-start; hub.RestoreRecoveryState("s", "r", uint64(i), target) }()
		go func() { defer wg.Done(); <-start; hub.Emit("s", "r", background("new"), false) }()
		close(start)
		wg.Wait()
		sawNew := false
		for len(target.Messages) > 0 {
			event := <-target.Messages
			var payload struct {
				Title string `json:"title"`
			}
			if json.Unmarshal(event.Event.Payload, &payload) != nil {
				t.Fatal("invalid background payload")
			}
			if payload.Title == "new" {
				sawNew = true
			}
			if sawNew && payload.Title == "old" {
				t.Fatal("outdated background state restored after update")
			}
		}
	}
	for i := 601; i <= 800; i++ {
		if !hub.SetTaskView(target, "s", TaskViewInterest{Generation: uint64(i), Detail: true, Recovery: true}) {
			t.Fatal("view rejected")
		}
		hub.Emit("s", "r", DriverEvent{Kind: "permission", Payload: json.RawMessage(`{"requestId":"p"}`)}, false)
		hub.Emit("s", "r", DriverEvent{Kind: "backgroundWork", Payload: json.RawMessage(`{"type":"upsert","key":{"kind":"process","providerId":"p"},"title":"worker","status":"running","startedAtMs":1,"updatedAtMs":2,"output":"","outputTruncated":false,"background":true,"canStop":true}`)}, false)
		<-target.Messages
		<-target.Messages
		start := make(chan struct{})
		var wg sync.WaitGroup
		wg.Add(2)
		go func() { defer wg.Done(); <-start; hub.RestoreRecoveryState("s", "r", uint64(i), target) }()
		go func() {
			defer wg.Done()
			<-start
			hub.Emit("s", "r", DriverEvent{Kind: "turnFinished", Payload: json.RawMessage(`null`)}, false)
		}()
		close(start)
		wg.Wait()
		sawPermission, sawSettlement := false, false
		for len(target.Messages) > 0 {
			event := <-target.Messages
			switch event.Event.Kind {
			case "permission":
				sawPermission = true
				if sawSettlement {
					t.Fatal("settled card restored afterward")
				}
			case "turnFinished":
				sawSettlement = true
			case "backgroundWork":
				if sawPermission && sawSettlement {
					t.Fatal("settlement interleaved with recovery snapshot")
				}
			}
		}
	}

}
