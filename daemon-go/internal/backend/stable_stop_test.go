package backend

import (
	"context"
	"encoding/json"
	"errors"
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

type stopFixture struct {
	task                    string
	calls                   atomic.Int32
	persistErr, errorBefore error
}

func (s *stopFixture) TaskID() string              { return s.task }
func (s *stopFixture) RecoveryControlsReady() bool { return true }
func (s *stopFixture) RecoveryProviderRequests(context.Context) ([]storage.StableRequestEvent, error) {
	return nil, nil
}
func (s *stopFixture) StopCurrentAndNotify(_ context.Context, _ string, _ uint64, _ storage.StopLabels, _ func() (string, error), notify func(error)) (runtimeipc.CommandReceipt, error) {
	s.calls.Add(1)
	if s.errorBefore != nil {
		return runtimeipc.CommandReceipt{}, s.errorBefore
	}
	notify(s.persistErr)
	return runtimeipc.CommandReceipt{Disposition: json.RawMessage(`{"state":"providerAccepted"}`)}, s.persistErr
}

func TestStableStopWebSocketPublishesAndCaches(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	const clientID = "00000000-0000-4000-8000-000000000003"
	const requestID = "00000000-0000-4000-8000-000000000004"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	fixture := &stopFixture{task: task}
	backend := &StableStopBackend{Hub: hub, Labels: storage.StopLabels{Stopped: "Stopped", BeforeStart: "Not started"}, Now: func() uint64 { return 5 }, NewID: func() (string, error) { return "00000000-0000-4000-8000-000000000005", nil }}
	if err = backend.Bind(task, runtime, fixture); err != nil {
		t.Fatal(err)
	}
	dispatcher := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: backend}
	connection := &transport.ExperimentalConnection{Dispatcher: dispatcher, Runtime: transport.NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&transport.Server{ProtocolVersion: 21, PrimaryToken: "test-token", Capabilities: transport.HelloCapabilities{DaemonVersion: "test"}, Pair: func(context.Context, string) transport.PairDecision { return transport.PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	client, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	_ = client.SetReadDeadline(time.Now().Add(5 * time.Second))
	if err = client.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "test-token", "clientId": clientID}); err != nil {
		t.Fatal(err)
	}
	var hello map[string]any
	if err = client.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
		t.Fatalf("hello: %+v %v", hello, err)
	}
	request := map[string]any{"type": "request", "requestId": requestID, "sessionId": task, "runtimeId": runtime, "command": map[string]any{"type": "cancel"}}
	if err = client.WriteJSON(request); err != nil {
		t.Fatal(err)
	}
	gotEvent, gotResponse := false, false
	for !gotEvent || !gotResponse {
		var message map[string]any
		if err = client.ReadJSON(&message); err != nil {
			t.Fatal(err)
		}
		switch message["type"] {
		case "event":
			event := message["event"].(map[string]any)
			if event["kind"] != "turnCancelled" || event["payload"] != nil || message["sessionId"] != task || message["runtimeId"] != runtime {
				t.Fatalf("stop event: %+v", message)
			}
			gotEvent = true
		case "response":
			gotResponse = true
		default:
			t.Fatalf("unexpected message: %+v", message)
		}
	}
	if err = client.WriteJSON(request); err != nil {
		t.Fatal(err)
	}
	var cached map[string]any
	if err = client.ReadJSON(&cached); err != nil || cached["type"] != "response" || fixture.calls.Load() != 1 {
		t.Fatalf("retry: %+v calls=%d err=%v", cached, fixture.calls.Load(), err)
	}
}

func TestStableStopFencesReplacementAndPublishesOnWriteFailure(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const old = "00000000-0000-4000-8000-000000000002"
	const next = "00000000-0000-4000-8000-000000000003"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	backend := &StableStopBackend{Hub: hub, NewID: func() (string, error) { return "00000000-0000-4000-8000-000000000004", nil }}
	previous := &stopFixture{task: task}
	current := &stopFixture{task: task, persistErr: errors.New("save failed")}
	if err = backend.Bind(task, old, previous); err != nil {
		t.Fatal(err)
	}
	if err = backend.Bind(task, next, current); err != nil {
		t.Fatal(err)
	}
	backend.Unbind(task, old)
	sub, err := hub.Subscribe(transport.Admission{}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	request := transport.Request{SessionID: task, RuntimeID: old, Command: json.RawMessage(`{"type":"cancel"}`)}
	if _, err = backend.Handle(context.Background(), request, ""); err == nil || previous.calls.Load() != 0 || current.calls.Load() != 0 {
		t.Fatal("old runtime was not fenced")
	}
	request.RuntimeID = next
	if _, err = backend.Handle(context.Background(), request, "agent"); err == nil || current.calls.Load() != 0 {
		t.Fatal("agent could cancel a task")
	}
	if _, err = backend.Handle(context.Background(), request, ""); err == nil || current.calls.Load() != 1 {
		t.Fatalf("write failure not returned: %v", err)
	}
	select {
	case event := <-sub.Messages:
		if event.Event.Kind != "turnCancelled" {
			t.Fatalf("wrong event: %+v", event)
		}
	case <-time.After(time.Second):
		t.Fatal("stop was not published after persistence failure")
	}
}
