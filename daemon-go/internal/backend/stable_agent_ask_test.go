package backend

import (
	"context"
	"encoding/json"
	"errors"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type aheadAskOwner struct {
	*stopFixture
	polled     bool
	finish     bool
	noProgress bool
}

func (o *aheadAskOwner) RecoveryWorkingTurn(context.Context) (bool, error) {
	if !o.polled {
		return false, storage.ErrWorkingTurnEventsPending
	}
	return !o.finish, nil
}

func (o *aheadAskOwner) PollAndNotify(_ context.Context, _, _, _ uint64, _ func() (string, error), publish func([]storage.StableDriverEvent), _ func() bool) (storage.StablePageResult, error) {
	if o.noProgress {
		return storage.StablePageResult{}, nil
	}
	o.polled = true
	kind := "turnStarted"
	if o.finish {
		kind = "turnFinished"
	}
	publish([]storage.StableDriverEvent{{Kind: kind, Payload: json.RawMessage(`{}`), Replayable: true}})
	return storage.StablePageResult{Committed: true}, nil
}

func TestAgentAskCatchesUpHostWorkingTurn(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	const id = "00000000-0000-4000-8000-000000000003"
	for _, tc := range []struct {
		name                                 string
		finish, noProgress, initiallyWorking bool
	}{
		{"working", false, false, false}, {"finished", true, false, false}, {"no progress", false, true, false}, {"stale working finished", true, false, true}, {"stale working no progress", false, true, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			hub, err := transport.NewHub()
			if err != nil {
				t.Fatal(err)
			}
			owner := &aheadAskOwner{stopFixture: &stopFixture{task: task}, finish: tc.finish, noProgress: tc.noProgress}
			backend := &StableRuntimeBackend{Hub: hub, AgentAskEnabled: func() bool { return true }, NewID: func() (string, error) { return id, nil }}
			if err = backend.Bind(task, runtime, owner); err != nil {
				t.Fatal(err)
			}
			if tc.initiallyWorking {
				hub.Emit(task, runtime, transport.DriverEvent{Kind: "turnStarted", Payload: json.RawMessage(`{}`)}, true)
			}
			backend.routes[task].pump = &runtimeEventPump{ctx: context.Background()}
			sub, err := hub.Subscribe(transport.Admission{}, "")
			if err != nil {
				t.Fatal(err)
			}
			defer hub.Unsubscribe(sub)
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			result := make(chan error, 1)
			go func() {
				_, err := backend.Handle(ctx, transport.Request{SessionID: task, Command: json.RawMessage(`{"type":"agentAsk","questions":[{"id":"q","header":"H","question":"Q"}]}`)}, task)
				result <- err
			}()
			if tc.finish || tc.noProgress {
				select {
				case err := <-result:
					if err == nil {
						t.Fatal("unverified turn accepted")
					}
				case <-time.After(5 * time.Second):
					t.Fatal("ask did not finish")
				}
				return
			}
			for {
				select {
				case event := <-sub.Messages:
					if event.Event.Kind == "userInputRequested" {
						cancel()
						if err := <-result; err != nil {
							t.Fatal(err)
						}
						return
					}
				case <-time.After(5 * time.Second):
					t.Fatal("question not published after catch-up")
				}
			}
		})
	}
}

func TestAgentAskBackendAnswersClarifiesAndDismisses(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	const id = "00000000-0000-4000-8000-000000000003"
	for _, tc := range []struct{ name, command, expected string }{
		{"answer", `{"type":"respondUserInput","requestId":"agent-ask-` + id + `","answers":[{"questionId":"q","answers":["yes"]}]}`, `"type":"answers"`},
		{"clarify", `{"type":"clarifyUserInput","requestId":"agent-ask-` + id + `","content":"more detail"}`, `"type":"clarified"`},
		{"dismiss", `{"type":"cancelUserInput","requestId":"agent-ask-` + id + `"}`, `"type":"cancelled"`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			hub, err := transport.NewHub()
			if err != nil {
				t.Fatal(err)
			}
			backend := &StableRuntimeBackend{Hub: hub, AgentAskEnabled: func() bool { return true }, NewID: func() (string, error) { return id, nil }}
			if err = backend.Bind(task, runtime, &stopFixture{task: task}); err != nil {
				t.Fatal(err)
			}
			sub, err := hub.Subscribe(transport.Admission{}, "")
			if err != nil {
				t.Fatal(err)
			}
			defer hub.Unsubscribe(sub)
			hub.Emit(task, runtime, transport.DriverEvent{Kind: "turnStarted", Payload: json.RawMessage(`{}`)}, true)
			<-sub.Messages
			ask := transport.Request{SessionID: "00000000-0000-0000-0000-000000000000", Command: json.RawMessage(`{"type":"agentAsk","questions":[{"id":"q","header":"Decision","question":"Proceed?"}]}`)}
			type response struct {
				raw json.RawMessage
				err error
			}
			finished := make(chan response, 1)
			go func() { raw, err := backend.Handle(context.Background(), ask, task); finished <- response{raw, err} }()
			select {
			case opened := <-sub.Messages:
				if opened.Event.Kind != "userInputRequested" || !strings.Contains(string(opened.Event.Payload), `"requestId":"agent-ask-`+id+`"`) || !strings.Contains(string(opened.Event.Payload), `"multiSelect":false`) {
					t.Fatalf("question: %+v", opened)
				}
			case <-time.After(5 * time.Second):
				t.Fatal("question not published")
			}
			if _, err := backend.Handle(context.Background(), ask, task); err == nil {
				t.Fatal("second question accepted")
			}
			reply := transport.Request{SessionID: task, RuntimeID: runtime, Command: json.RawMessage(tc.command)}
			if result, err := backend.Handle(context.Background(), reply, ""); err != nil || !strings.Contains(string(result), `"type":"ack"`) {
				t.Fatalf("reply: %s %v", result, err)
			}
			if settled := <-sub.Messages; settled.Event.Kind != "requestSettled" {
				t.Fatalf("settlement: %+v", settled)
			}
			select {
			case result := <-finished:
				if result.err != nil || !strings.Contains(string(result.raw), `"type":"agentAskResult"`) || !strings.Contains(string(result.raw), tc.expected) {
					t.Fatalf("ask result: %s %v", result.raw, result.err)
				}
			case <-time.After(5 * time.Second):
				t.Fatal("agent did not receive the outcome")
			}
		})
	}
}

func TestAgentAskRejectsDisabledMalformedAndIdle(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	backend := &StableRuntimeBackend{Hub: hub}
	if err = backend.Bind(task, runtime, &stopFixture{task: task}); err != nil {
		t.Fatal(err)
	}
	ask := transport.Request{SessionID: task, Command: json.RawMessage(`{"type":"agentAsk","questions":[{"id":"q","header":"H","question":"Q"}]}`)}
	if _, err = backend.Handle(context.Background(), ask, task); err == nil {
		t.Fatal("disabled ask accepted")
	}
	backend.AgentAskEnabled = func() bool { return true }
	if _, err = backend.Handle(context.Background(), ask, task); err == nil {
		t.Fatal("idle ask accepted")
	}
	hub.Emit(task, runtime, transport.DriverEvent{Kind: "turnStarted", Payload: json.RawMessage(`{}`)}, true)
	ingress := transport.ExecuteAgentIngress(context.Background(), backend, task, runtime, "00000000-0000-4000-8000-000000000003", ask.Command)
	if !strings.Contains(string(ingress), `"outcome":"failed"`) || !strings.Contains(string(ingress), "stable host ingress") {
		t.Fatalf("long-lived shared ingress was not fenced: %s", ingress)
	}
	stale := transport.ExecuteDeferredAgentIngress(context.Background(), backend, task, "00000000-0000-4000-8000-000000000009", "00000000-0000-4000-8000-000000000003", ask.Command)
	if !strings.Contains(string(stale), `"outcome":"failed"`) || !strings.Contains(string(stale), "runtime was replaced") {
		t.Fatalf("stale ingress reached the current runtime: %s", stale)
	}
	for _, command := range []string{`{"type":"agentAsk","questions":[]}`, `{"type":"agentAsk","questions":[{"id":"q","header":"H","question":"Q","multiSelect":null}]}`, `{"type":"agentAsk","questions":[{"id":"q","header":"H","question":"Q","options":null}]}`} {
		ask.Command = json.RawMessage(command)
		if _, err = backend.Handle(context.Background(), ask, task); err == nil {
			t.Fatalf("malformed ask accepted: %s", command)
		}
	}
}

func TestAgentAskContextCancellationSettlesCard(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	const id = "00000000-0000-4000-8000-000000000003"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	backend := &StableRuntimeBackend{Hub: hub, AgentAskEnabled: func() bool { return true }, NewID: func() (string, error) { return id, nil }}
	if err = backend.Bind(task, runtime, &stopFixture{task: task}); err != nil {
		t.Fatal(err)
	}
	sub, err := hub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	hub.Emit(task, runtime, transport.DriverEvent{Kind: "turnStarted", Payload: json.RawMessage(`{}`)}, true)
	<-sub.Messages
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	result := make(chan json.RawMessage, 1)
	go func() {
		raw, _ := backend.Handle(ctx, transport.Request{SessionID: task, Command: json.RawMessage(`{"type":"agentAsk","questions":[{"id":"q","header":"H","question":"Q"}]}`)}, task)
		result <- raw
	}()
	select {
	case event := <-sub.Messages:
		if event.Event.Kind != "userInputRequested" {
			t.Fatalf("unexpected event: %+v", event)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("question not published")
	}
	cancel()
	select {
	case event := <-sub.Messages:
		if event.Event.Kind != "requestSettled" {
			t.Fatalf("unexpected event: %+v", event)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("question was not settled")
	}
	select {
	case raw := <-result:
		if !strings.Contains(string(raw), `"type":"cancelled"`) {
			t.Fatalf("unexpected outcome: %s", raw)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("cancelled ask did not finish")
	}
}

type recoveredAskOwner struct {
	*stopFixture
	working bool
	observe func()
	failure error
}

type failedAskCardOwner struct{ *recoveredAskOwner }

func (*failedAskCardOwner) LockAgentAskPublication(context.Context) (func(), error) {
	return func() {}, nil
}

type answerIntentTestOwner struct {
	*stopFixture
	recorded chan struct{}
}

func (o *answerIntentTestOwner) RecoveryWorkingTurnID(context.Context) (string, error) {
	return "00000000-0000-4000-8000-000000000004", nil
}
func (o *answerIntentTestOwner) RecordAgentAskAnswerIntent(context.Context, string, string, json.RawMessage) error {
	close(o.recorded)
	return nil
}

func TestAgentAskReplyWaitsForDurableCompletion(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	for _, failed := range []bool{false, true} {
		hub, err := transport.NewHub()
		if err != nil {
			t.Fatal(err)
		}
		owner := &answerIntentTestOwner{stopFixture: &stopFixture{task: task}, recorded: make(chan struct{})}
		backend := &StableRuntimeBackend{Hub: hub}
		if err := backend.Bind(task, runtime, owner); err != nil {
			t.Fatal(err)
		}
		sub, err := hub.Subscribe(transport.Admission{}, "")
		if err != nil {
			t.Fatal(err)
		}
		defer hub.Unsubscribe(sub)
		_, stamp, _ := hub.AgentTurnObservation(task, runtime)
		completion := runtimeipc.NewIngressCompletion()
		result, err := hub.ParkDurableAgentAsk(task, runtime, "agent-ask-1", json.RawMessage(`[]`), stamp, completion.Done())
		if err != nil {
			t.Fatal(err)
		}
		if event := <-sub.Messages; event.Event.Kind != "userInputRequested" {
			t.Fatalf("opening: %+v", event)
		}
		done := make(chan error, 1)
		go func() {
			_, err := backend.Handle(context.Background(), transport.Request{SessionID: task, RuntimeID: runtime, Command: json.RawMessage(`{"type":"cancelUserInput","requestId":"agent-ask-1"}`)}, "")
			done <- err
		}()
		<-result
		select {
		case <-owner.recorded:
		default:
			t.Fatal("answer delivered before intent")
		}
		select {
		case event := <-sub.Messages:
			t.Fatalf("settlement preceded persistence: %+v", event)
		default:
		}
		select {
		case err := <-done:
			t.Fatalf("reply preceded persistence: %v", err)
		default:
		}
		if failed {
			completion.Finish(errors.New("receipt write failed"))
		} else {
			completion.Finish(nil)
		}
		if err := <-done; (err != nil) != failed {
			t.Fatalf("reply after persistence: %v", err)
		}
		if failed {
			select {
			case event := <-sub.Messages:
				t.Fatalf("failed write settled question: %+v", event)
			default:
			}
		} else {
			select {
			case event := <-sub.Messages:
				if event.Event.Kind != "requestSettled" {
					t.Fatalf("settlement: %+v", event)
				}
			case <-time.After(time.Second):
				t.Fatal("missing durable settlement")
			}
		}
	}
}

func (o *failedAskCardOwner) RecoveryWorkingTurnID(context.Context) (string, error) {
	return "00000000-0000-4000-8000-000000000004", nil
}
func (o *failedAskCardOwner) PrepareAgentAskCard(context.Context, string, string, string, json.RawMessage) error {
	return errors.New("injected card write failure")
}

func TestAgentAskDoesNotPublishWhenCardPersistenceFails(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	const id = "00000000-0000-4000-8000-000000000003"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	owner := &failedAskCardOwner{&recoveredAskOwner{stopFixture: &stopFixture{task: task}, working: true}}
	backend := &StableRuntimeBackend{Hub: hub, AgentAskEnabled: func() bool { return true }, NewID: func() (string, error) { return id, nil }}
	if err := backend.Bind(task, runtime, owner); err != nil {
		t.Fatal(err)
	}
	sub, err := hub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	ctx := runtimeipc.WithIngressCompletion(context.Background(), runtimeipc.NewIngressCompletion())
	_, err = backend.Handle(ctx, transport.Request{RequestID: id, SessionID: task, RuntimeID: runtime, StableIngress: true, DeferredIngress: true, Command: json.RawMessage(`{"type":"agentAsk","questions":[{"id":"q","header":"H","question":"Q"}]}`)}, task)
	if err == nil || !strings.Contains(err.Error(), "injected card write failure") {
		t.Fatalf("card write failure: %v", err)
	}
	select {
	case event := <-sub.Messages:
		t.Fatalf("card published after failed write: %+v", event)
	default:
	}
}

func (o *recoveredAskOwner) RecoveryWorkingTurn(context.Context) (bool, error) {
	if o.observe != nil {
		o.observe()
	}
	return o.working, o.failure
}

func TestAgentAskCancelledDuringHostObservationDoesNotPublish(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	const id = "00000000-0000-4000-8000-000000000003"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	owner := &recoveredAskOwner{stopFixture: &stopFixture{task: task}, working: true, observe: cancel}
	backend := &StableRuntimeBackend{Hub: hub, AgentAskEnabled: func() bool { return true }, NewID: func() (string, error) { return id, nil }}
	if err := backend.Bind(task, runtime, owner); err != nil {
		t.Fatal(err)
	}
	sub, err := hub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	_, err = backend.Handle(ctx, transport.Request{SessionID: task, Command: json.RawMessage(`{"type":"agentAsk","questions":[{"id":"q","header":"H","question":"Q"}]}`)}, task)
	if !errors.Is(err, context.Canceled) {
		t.Fatalf("expected cancellation, got %v", err)
	}
	select {
	case event := <-sub.Messages:
		t.Fatalf("cancelled question published: %+v", event)
	default:
	}
}

func TestAgentAskRejectsStaleHubWorkingState(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	const id = "00000000-0000-4000-8000-000000000003"
	for _, failure := range []error{nil, errors.New("host unavailable")} {
		hub, err := transport.NewHub()
		if err != nil {
			t.Fatal(err)
		}
		owner := &recoveredAskOwner{stopFixture: &stopFixture{task: task}, failure: failure}
		backend := &StableRuntimeBackend{Hub: hub, AgentAskEnabled: func() bool { return true }, NewID: func() (string, error) { return id, nil }}
		if err := backend.Bind(task, runtime, owner); err != nil {
			t.Fatal(err)
		}
		hub.Emit(task, runtime, transport.DriverEvent{Kind: "turnStarted", Payload: json.RawMessage(`{}`)}, true)
		ctx, cancel := context.WithTimeout(context.Background(), time.Second)
		_, err = backend.Handle(ctx, transport.Request{SessionID: task, Command: json.RawMessage(`{"type":"agentAsk","questions":[{"id":"q","header":"H","question":"Q"}]}`)}, task)
		cancel()
		if err == nil {
			t.Fatalf("stale hub state accepted with host failure %v", failure)
		}
	}
}

func TestAgentAskRecoversWorkingTurnOnlyWithoutNewerEvents(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	const id = "00000000-0000-4000-8000-000000000003"
	for _, tc := range []struct {
		name           string
		working, newer bool
	}{
		{"working", true, false}, {"not working", false, false}, {"newer finish", true, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			hub, err := transport.NewHub()
			if err != nil {
				t.Fatal(err)
			}
			owner := &recoveredAskOwner{stopFixture: &stopFixture{task: task}, working: tc.working}
			if tc.newer {
				owner.observe = func() {
					hub.Emit(task, runtime, transport.DriverEvent{Kind: "turnFinished", Payload: json.RawMessage(`{}`)}, true)
				}
			}
			backend := &StableRuntimeBackend{Hub: hub, AgentAskEnabled: func() bool { return true }, NewID: func() (string, error) { return id, nil }}
			if err = backend.Bind(task, runtime, owner); err != nil {
				t.Fatal(err)
			}
			sub, err := hub.Subscribe(transport.Admission{}, "")
			if err != nil {
				t.Fatal(err)
			}
			defer hub.Unsubscribe(sub)
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			result := make(chan error, 1)
			go func() {
				_, err := backend.Handle(ctx, transport.Request{SessionID: task, Command: json.RawMessage(`{"type":"agentAsk","questions":[{"id":"q","header":"H","question":"Q"}]}`)}, task)
				result <- err
			}()
			if !tc.working || tc.newer {
				select {
				case err := <-result:
					if err == nil {
						t.Fatal("unverified turn accepted")
					}
				case <-time.After(5 * time.Second):
					t.Fatal("ask did not reject")
				}
				return
			}
			select {
			case event := <-sub.Messages:
				if event.Event.Kind != "userInputRequested" {
					t.Fatalf("event: %+v", event)
				}
			case <-time.After(5 * time.Second):
				t.Fatal("recovered turn did not publish")
			}
			cancel()
			select {
			case err := <-result:
				if err != nil {
					t.Fatal(err)
				}
			case <-time.After(5 * time.Second):
				t.Fatal("ask did not finish")
			}
		})
	}
}

type takeoverAskTestOwner struct {
	*stopFixture
	saved json.RawMessage
	card  string
}

func (*takeoverAskTestOwner) LockAgentAskPublication(context.Context) (func(), error) {
	return func() {}, nil
}

func (o *takeoverAskTestOwner) RecoveryWorkingTurnID(context.Context) (string, error) {
	return "00000000-0000-4000-8000-000000000004", nil
}
func (o *takeoverAskTestOwner) ClaimPreparedAgentAsk(context.Context, string, *runtimeipc.InspectedIngress) (string, json.RawMessage, json.RawMessage, error) {
	return o.card, o.saved, nil, nil
}
func (o *takeoverAskTestOwner) RecordAgentAskAnswerIntent(context.Context, string, string, json.RawMessage) error {
	return nil
}

func TestRecoveredAgentAskUsesOriginalCardAndWaitsForReceipt(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	const requestID = "00000000-0000-4000-8000-000000000003"
	const card = "agent-ask-00000000-0000-4000-8000-000000000005"
	for _, mismatch := range []bool{false, true} {
		t.Run(map[bool]string{false: "matching", true: "changed payload"}[mismatch], func(t *testing.T) {
			hub, err := transport.NewHub()
			if err != nil {
				t.Fatal(err)
			}
			saved := json.RawMessage(`[{"id":"q","header":"H","question":"Q","options":[],"multiSelect":false}]`)
			if mismatch {
				saved = json.RawMessage(`[{"id":"other"}]`)
			}
			owner := &takeoverAskTestOwner{stopFixture: &stopFixture{task: task}, saved: saved, card: card}
			backend := &StableRuntimeBackend{Hub: hub, AgentAskEnabled: func() bool { return true }}
			if err = backend.Bind(task, runtime, owner); err != nil {
				t.Fatal(err)
			}
			sub, err := hub.Subscribe(transport.Admission{}, "")
			if err != nil {
				t.Fatal(err)
			}
			defer hub.Unsubscribe(sub)
			hub.Emit(task, runtime, transport.DriverEvent{Kind: "turnStarted", Payload: json.RawMessage(`{}`)}, true)
			<-sub.Messages
			completion := runtimeipc.NewIngressCompletion()
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			ctx = runtimeipc.WithIngressCompletion(ctx, completion)
			ctx = runtimeipc.WithIngressRecovery(ctx, &runtimeipc.InspectedIngress{Request: runtimeipc.ForwardedRequest{RequestID: requestID}})
			result := make(chan error, 1)
			go func() {
				_, err := backend.Handle(ctx, transport.Request{RequestID: requestID, SessionID: task, RuntimeID: runtime, Command: json.RawMessage(`{"type":"agentAsk","questions":[{"id":"q","header":"H","question":"Q"}]}`), StableIngress: true, DeferredIngress: true}, task)
				result <- err
			}()
			if mismatch {
				if err := <-result; err == nil {
					t.Fatal("changed payload accepted")
				}
				select {
				case event := <-sub.Messages:
					t.Fatalf("changed question published: %+v", event)
				default:
				}
				return
			}
			select {
			case event := <-sub.Messages:
				if event.Event.Kind != "userInputRequested" || !strings.Contains(string(event.Event.Payload), card) {
					t.Fatalf("restored event: %+v", event)
				}
			case <-time.After(5 * time.Second):
				t.Fatal("question was not restored")
			}
			reply := make(chan error, 1)
			go func() {
				_, err := backend.Handle(context.Background(), transport.Request{SessionID: task, RuntimeID: runtime, Command: json.RawMessage(`{"type":"cancelUserInput","requestId":"` + card + `"}`)}, "")
				reply <- err
			}()
			if err := <-result; err != nil {
				t.Fatal(err)
			}
			select {
			case err := <-reply:
				t.Fatalf("reply preceded receipt: %v", err)
			default:
			}
			completion.Finish(nil)
			if err := <-reply; err != nil {
				t.Fatal(err)
			}
		})
	}
}
