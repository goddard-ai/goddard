package backend

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

type promptFixture struct {
	stopFixture
	entered, release chan struct{}
	submitted        atomic.Int32
	prompt           storage.SubmittedPrompt
	delivery         storage.StableSubmission
	configuration    json.RawMessage
	disposition      string
}

func (f *promptFixture) ConfirmStableOptions(context.Context, context.Context, storage.StableSessionOptions, func() (string, error), func()) (bool, error) {
	return true, nil
}
func (f *promptFixture) SubmitConfiguredPromptAndEnqueue(ctx context.Context, prompt storage.SubmittedPrompt, delivery storage.StableSubmission, mode string, configuration json.RawMessage, _ bool, seconds, millis uint64, notify func(), gate func(func()) error) (runtimeipc.CommandReceipt, error) {
	return f.SubmitPromptAndEnqueue(ctx, prompt, delivery, mode, configuration, seconds, millis, notify, gate)
}

func (f *promptFixture) SubmitPromptAndEnqueue(_ context.Context, prompt storage.SubmittedPrompt, delivery storage.StableSubmission, _ string, configuration json.RawMessage, _, _ uint64, notify func(), gate func(func()) error) (runtimeipc.CommandReceipt, error) {
	f.prompt = prompt
	f.delivery = delivery
	f.configuration = append(json.RawMessage(nil), configuration...)
	notify()
	if f.entered != nil {
		close(f.entered)
		<-f.release
	}
	enqueue := func() { f.submitted.Add(1) }
	if gate != nil {
		if err := gate(enqueue); err != nil {
			return runtimeipc.CommandReceipt{}, err
		}
	} else {
		enqueue()
	}
	disposition := f.disposition
	if disposition == "" {
		disposition = `{"state":"providerAccepted"}`
	}
	return runtimeipc.CommandReceipt{Disposition: json.RawMessage(disposition)}, nil
}

func TestStablePromptWebSocketPublishesOriginalIdentity(t *testing.T) {
	for _, state := range []string{"providerAccepted", "locallyHeld"} {
		t.Run(state, func(t *testing.T) { testStablePromptWebSocketPublishesOriginalIdentity(t, state) })
	}
}

func testStablePromptWebSocketPublishesOriginalIdentity(t *testing.T, state string) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	const clientID = "00000000-0000-4000-8000-000000000003"
	const requestID = "00000000-0000-4000-8000-000000000004"
	const turn = "00000000-0000-4000-8000-000000000005"
	const messageID = "00000000-0000-4000-8000-000000000006"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	fixture := &promptFixture{stopFixture: stopFixture{task: task}, disposition: fmt.Sprintf(`{"state":%q}`, state)}
	backend := &StableStopBackend{Hub: hub}
	if err = backend.Bind(task, runtime, fixture); err != nil {
		t.Fatal(err)
	}
	dispatcher := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: backend}
	connection := &transport.ExperimentalConnection{Dispatcher: dispatcher, Runtime: transport.NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&transport.Server{ProtocolVersion: 21, PrimaryToken: "fixture-token", Capabilities: transport.HelloCapabilities{DaemonVersion: "test"}, Pair: func(context.Context, string) transport.PairDecision { return transport.PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	client, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	_ = client.SetReadDeadline(time.Now().Add(5 * time.Second))
	if err = client.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "fixture-token", "clientId": clientID}); err != nil {
		t.Fatal(err)
	}
	var hello map[string]any
	if err = client.ReadJSON(&hello); err != nil {
		t.Fatal(err)
	}
	command := map[string]any{"type": "promptWithConfiguration", "prompt": "provider text", "turnId": turn, "messageId": messageID, "configuration": map[string]any{"provider": "devin", "options": map[string]any{"mode": "ask"}}, "presentation": map[string]any{"content": "human text", "displayContent": "shown", "atoms": []any{map[string]any{"label": "chip", "payload": "value"}}, "fromDurableQueue": true}}
	if err = client.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": task, "runtimeId": runtime, "command": command}); err != nil {
		t.Fatal(err)
	}
	eventSeen, responseSeen := false, false
	for !eventSeen || !responseSeen {
		var item map[string]any
		if err = client.ReadJSON(&item); err != nil {
			t.Fatal(err)
		}
		switch item["type"] {
		case "event":
			event := item["event"].(map[string]any)
			payload := event["payload"].(map[string]any)
			if event["kind"] != "promptSubmitted" || payload["message"] != "human text" || payload["turnId"] != turn || payload["messageId"] != messageID || payload["hidden"] != false {
				t.Fatalf("event: %+v", item)
			}
			eventSeen = true
		case "response":
			outcome, ok := item["outcome"].(map[string]any)
			if !ok || outcome["status"] != "ok" {
				t.Fatalf("prompt response: %+v", item)
			}
			responseSeen = true
		default:
			t.Fatalf("unexpected: %+v", item)
		}
	}
	if fixture.submitted.Load() != 1 || fixture.delivery.Input != "provider text" || fixture.prompt.Message != "human text" || fixture.prompt.Presentation == nil || !fixture.prompt.Presentation.FromDurableQueue || len(fixture.prompt.Presentation.Atoms) != 1 || len(fixture.configuration) == 0 {
		t.Fatal("prompt content or presentation was not forwarded")
	}
}

func TestStablePromptStopWinsBeforeEnqueue(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	fixture := &promptFixture{stopFixture: stopFixture{task: task}, entered: make(chan struct{}), release: make(chan struct{})}
	backend := &StableStopBackend{Hub: hub}
	if err = backend.Bind(task, runtime, fixture); err != nil {
		t.Fatal(err)
	}
	sub, err := hub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	dispatcher := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: backend}
	queues := transport.NewRuntimeQueues(dispatcher)
	prompt := transport.Request{RequestID: "00000000-0000-4000-8000-000000000003", SessionID: task, RuntimeID: runtime, Command: json.RawMessage(`{"type":"prompt","prompt":"work"}`)}
	first, err := queues.Submit(context.Background(), prompt, transport.Admission{}, 200)
	if err != nil {
		t.Fatal(err)
	}
	select {
	case <-fixture.entered:
	case <-time.After(3 * time.Second):
		t.Fatal("prompt did not reach the enqueue boundary")
	}
	cancel := transport.Request{RequestID: "00000000-0000-4000-8000-000000000004", SessionID: task, RuntimeID: runtime, Command: json.RawMessage(`{"type":"cancel"}`)}
	stopped, err := queues.Submit(context.Background(), cancel, transport.Admission{}, 100)
	if err != nil {
		t.Fatal(err)
	}
	close(fixture.release)
	for _, result := range []<-chan transport.RuntimeResult{first, stopped} {
		select {
		case r := <-result:
			if r.Err != nil || !strings.Contains(string(r.Dispatch.Outcome), `"status":"ok"`) {
				t.Fatalf("command failed: %+v", r)
			}
		case <-time.After(3 * time.Second):
			t.Fatal("command timed out")
		}
	}
	if fixture.submitted.Load() != 0 || fixture.calls.Load() != 1 {
		t.Fatalf("Stop lost the enqueue race: submitted=%d stop=%d", fixture.submitted.Load(), fixture.calls.Load())
	}
	firstEvent := <-sub.Messages
	secondEvent := <-sub.Messages
	if firstEvent.Event.Kind != "promptSubmitted" || secondEvent.Event.Kind != "turnCancelled" {
		t.Fatalf("event order: %s %s", firstEvent.Event.Kind, secondEvent.Event.Kind)
	}
}

func TestStablePromptWireValidation(t *testing.T) {
	next := func() (string, error) { return "00000000-0000-4000-8000-000000000001", nil }
	for _, tc := range []struct {
		name, kind, raw string
		ok              bool
	}{
		{"legacy plan", "prompt", `{"type":"prompt","prompt":"work","runtimeMode":"plan"}`, true},
		{"null prompt", "prompt", `{"type":"prompt","prompt":null}`, false},
		{"null attachments", "prompt", `{"type":"prompt","prompt":"work","attachments":null}`, false},
		{"duplicate known field", "prompt", `{"type":"prompt","prompt":"a","prompt":"b"}`, false},
		{"duplicate unknown field", "prompt", `{"type":"prompt","prompt":"work","future":1,"future":2}`, true},
		{"missing configuration", "promptWithConfiguration", `{"type":"promptWithConfiguration","prompt":"work"}`, false},
		{"null queue flag", "promptWithConfiguration", `{"type":"promptWithConfiguration","prompt":"work","configuration":{},"presentation":{"fromDurableQueue":null}}`, false},
		{"bad atoms", "promptWithConfiguration", `{"type":"promptWithConfiguration","prompt":"work","configuration":{},"presentation":{"atoms":null}}`, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			got, err := parseStablePrompt(json.RawMessage(tc.raw), tc.kind, next)
			if (err == nil) != tc.ok {
				t.Fatalf("ok=%v err=%v", tc.ok, err)
			}
			if tc.name == "legacy plan" && got.mode != "ask" {
				t.Fatalf("legacy mode: %q", got.mode)
			}
		})
	}
}

type waitingConfiguredPrompt struct {
	stopFixture
	started   chan struct{}
	persisted atomic.Int32
}

func (f *waitingConfiguredPrompt) ConfirmStableOptions(parent context.Context, ctx context.Context, _ storage.StableSessionOptions, _ func() (string, error), beforeWait func()) (bool, error) {
	beforeWait()
	close(f.started)
	<-ctx.Done()
	if parent.Err() != nil {
		return false, errors.New("stop cancelled the command context")
	}
	return false, nil
}
func (f *waitingConfiguredPrompt) SubmitPromptAndEnqueue(context.Context, storage.SubmittedPrompt, storage.StableSubmission, string, json.RawMessage, uint64, uint64, func(), func(func()) error) (runtimeipc.CommandReceipt, error) {
	return runtimeipc.CommandReceipt{}, errors.New("unexpected ordinary prompt")
}
func (f *waitingConfiguredPrompt) SubmitConfiguredPromptAndEnqueue(_ context.Context, _ storage.SubmittedPrompt, _ storage.StableSubmission, _ string, _ json.RawMessage, stopped bool, _, _ uint64, notify func(), _ func(func()) error) (runtimeipc.CommandReceipt, error) {
	if !stopped {
		return runtimeipc.CommandReceipt{}, errors.New("stopped prompt was not marked")
	}
	f.persisted.Add(1)
	notify()
	return runtimeipc.CommandReceipt{}, nil
}

func TestConfiguredPromptStopWhileWaiting(t *testing.T) {
	for _, queued := range []bool{false, true} {
		t.Run(fmt.Sprintf("queued=%v", queued), func(t *testing.T) {
			const task = "00000000-0000-4000-8000-000000000001"
			const runtime = "00000000-0000-4000-8000-000000000002"
			hub, err := transport.NewHub()
			if err != nil {
				t.Fatal(err)
			}
			fixture := &waitingConfiguredPrompt{stopFixture: stopFixture{task: task}, started: make(chan struct{})}
			backend := &StableRuntimeBackend{Hub: hub}
			if err = backend.Bind(task, runtime, fixture); err != nil {
				t.Fatal(err)
			}
			sub, err := hub.Subscribe(transport.Admission{}, "")
			if err != nil {
				t.Fatal(err)
			}
			defer hub.Unsubscribe(sub)
			queues := transport.NewRuntimeQueues(&transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: backend})
			command, _ := json.Marshal(map[string]any{"type": "promptWithConfiguration", "prompt": "work", "configuration": map[string]any{"provider": "devin", "options": map[string]any{"mode": "ask"}}, "presentation": map[string]any{"fromDurableQueue": queued}})
			first, err := queues.Submit(context.Background(), transport.Request{RequestID: "00000000-0000-4000-8000-000000000003", SessionID: task, RuntimeID: runtime, Command: command}, transport.Admission{}, len(command))
			if err != nil {
				t.Fatal(err)
			}
			select {
			case <-fixture.started:
			case <-time.After(3 * time.Second):
				t.Fatal("configuration wait did not start")
			}
			stop, err := queues.Submit(context.Background(), transport.Request{RequestID: "00000000-0000-4000-8000-000000000004", SessionID: task, RuntimeID: runtime, Command: json.RawMessage(`{"type":"cancel"}`)}, transport.Admission{}, 32)
			if err != nil {
				t.Fatal(err)
			}
			var firstResult, stopResult transport.RuntimeResult
			select {
			case firstResult = <-first:
			case <-time.After(3 * time.Second):
				t.Fatal("configured prompt did not finish")
			}
			select {
			case stopResult = <-stop:
			case <-time.After(3 * time.Second):
				t.Fatal("stop did not finish")
			}
			if firstResult.Err != nil || stopResult.Err != nil || !strings.Contains(string(stopResult.Dispatch.Outcome), `"status":"ok"`) {
				t.Fatalf("results: %+v %+v", firstResult, stopResult)
			}
			if queued {
				if fixture.persisted.Load() != 0 || !strings.Contains(string(firstResult.Dispatch.Outcome), `"code":"configurationRejected"`) {
					t.Fatalf("queued prompt was not parked: %s", firstResult.Dispatch.Outcome)
				}
			} else if fixture.persisted.Load() != 1 || !strings.Contains(string(firstResult.Dispatch.Outcome), `"status":"ok"`) {
				t.Fatalf("stopped prompt was not retained: %s", firstResult.Dispatch.Outcome)
			}
			if fixture.calls.Load() != 1 {
				t.Fatalf("stop calls: %d", fixture.calls.Load())
			}
			wantEvents := []string{"promptSubmitted", "turnCancelled"}
			if queued {
				wantEvents = []string{"turnCancelled"}
			}
			for _, want := range wantEvents {
				select {
				case event := <-sub.Messages:
					if event.Event.Kind != want {
						t.Fatalf("event order: got %s want %s", event.Event.Kind, want)
					}
				case <-time.After(3 * time.Second):
					t.Fatalf("missing %s event", want)
				}
			}
		})
	}
}

type serializedPromptOwner struct {
	promptFixture
	optionsCalls             atomic.Int32
	started, release, second chan struct{}
	violation                atomic.Bool
}

func (f *serializedPromptOwner) ConfirmStableOptions(_ context.Context, _ context.Context, _ storage.StableSessionOptions, _ func() (string, error), beforeWait func()) (bool, error) {
	if f.optionsCalls.Add(1) == 1 {
		beforeWait()
		close(f.started)
		<-f.release
		return true, nil
	}
	if f.submitted.Load() != 1 {
		f.violation.Store(true)
	}
	close(f.second)
	return true, nil
}

func TestConfiguredPromptKeepsSettingsThroughEnqueue(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	fixture := &serializedPromptOwner{promptFixture: promptFixture{stopFixture: stopFixture{task: task}}, started: make(chan struct{}), release: make(chan struct{}), second: make(chan struct{})}
	backend := &StableRuntimeBackend{Hub: hub}
	if err = backend.Bind(task, runtime, fixture); err != nil {
		t.Fatal(err)
	}
	first := make(chan error, 1)
	go func() {
		_, err := backend.Handle(context.Background(), transport.Request{SessionID: task, RuntimeID: runtime, Command: json.RawMessage(`{"type":"promptWithConfiguration","prompt":"work","configuration":{"provider":"devin","options":{"mode":"ask"}}}`)}, "")
		first <- err
	}()
	select {
	case <-fixture.started:
	case <-time.After(3 * time.Second):
		t.Fatal("first settings wait did not start")
	}
	second := make(chan error, 1)
	go func() {
		_, err := backend.Handle(context.Background(), transport.Request{SessionID: task, RuntimeID: runtime, Command: json.RawMessage(`{"type":"applyOptions","options":{"mode":"ask"}}`)}, "")
		second <- err
	}()
	select {
	case <-fixture.second:
		t.Fatal("second settings operation passed the waiting prompt")
	case <-time.After(100 * time.Millisecond):
	}
	close(fixture.release)
	for _, done := range []<-chan error{first, second} {
		select {
		case err := <-done:
			if err != nil {
				t.Fatal(err)
			}
		case <-time.After(3 * time.Second):
			t.Fatal("settings operation did not finish")
		}
	}
	if fixture.violation.Load() {
		t.Fatal("settings changed before prompt enqueue")
	}
}

func TestSettingsGateWaitStopsWhenRouteRetires(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	fixture := &serializedPromptOwner{promptFixture: promptFixture{stopFixture: stopFixture{task: task}}, started: make(chan struct{}), release: make(chan struct{}), second: make(chan struct{})}
	backend := &StableRuntimeBackend{Hub: hub}
	if err = backend.Bind(task, runtime, fixture); err != nil {
		t.Fatal(err)
	}
	first := make(chan json.RawMessage, 1)
	go func() {
		result, _ := backend.Handle(context.Background(), transport.Request{SessionID: task, RuntimeID: runtime, Command: json.RawMessage(`{"type":"promptWithConfiguration","prompt":"work","configuration":{"provider":"devin","options":{"mode":"ask"}}}`)}, "")
		first <- result
	}()
	select {
	case <-fixture.started:
	case <-time.After(3 * time.Second):
		t.Fatal("first settings wait did not start")
	}
	second := make(chan error, 1)
	go func() {
		_, err := backend.Handle(context.Background(), transport.Request{SessionID: task, RuntimeID: runtime, Command: json.RawMessage(`{"type":"applyOptions","options":{"mode":"ask"}}`)}, "")
		second <- err
	}()
	select {
	case err := <-second:
		t.Fatalf("second settings operation did not wait: %v", err)
	case <-time.After(100 * time.Millisecond):
	}
	backend.Unbind(task, runtime)
	select {
	case err := <-second:
		if err == nil {
			t.Fatal("retired route accepted settings")
		}
	case <-time.After(3 * time.Second):
		t.Fatal("retired route did not wake settings waiter")
	}
	close(fixture.release)
	select {
	case outcome := <-first:
		if !strings.Contains(string(outcome), `"code":"configurationRejected"`) {
			t.Fatalf("retired prompt: %s", outcome)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("retired prompt did not finish")
	}
	if fixture.submitted.Load() != 0 {
		t.Fatal("retired prompt was enqueued")
	}
}
