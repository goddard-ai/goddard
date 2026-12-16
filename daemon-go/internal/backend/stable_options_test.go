package backend

import (
	"context"
	"encoding/json"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

type waitingOptionsOwner struct {
	stopFixture
	started chan struct{}
}

func TestStableOptionsWaitRejectsReplacedRoute(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	owner := &waitingOptionsOwner{stopFixture: stopFixture{task: task}, started: make(chan struct{})}
	backend := &StableRuntimeBackend{Hub: hub}
	if err = backend.Bind(task, runtime, owner); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	result := make(chan error, 1)
	go func() {
		_, err := backend.Handle(ctx, transport.Request{SessionID: task, RuntimeID: runtime, Command: json.RawMessage(`{"type":"applyOptions","options":{"mode":"ask"}}`)}, "")
		result <- err
	}()
	select {
	case <-owner.started:
	case <-time.After(3 * time.Second):
		t.Fatal("options wait did not start")
	}
	backend.Unbind(task, runtime)
	if err = backend.Bind(task, "00000000-0000-4000-8000-000000000003", &stopFixture{task: task}); err != nil {
		t.Fatal(err)
	}
	cancel()
	select {
	case err := <-result:
		if err == nil {
			t.Fatal("replaced runtime reported success")
		}
	case <-time.After(3 * time.Second):
		t.Fatal("replaced wait did not finish")
	}
}

func (w *waitingOptionsOwner) ConfirmStableOptions(_ context.Context, ctx context.Context, _ storage.StableSessionOptions, _ func() (string, error), beforeWait func()) (bool, error) {
	beforeWait()
	close(w.started)
	<-ctx.Done()
	return false, nil
}

func TestStableOptionsWaitIsInterruptedByStop(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	owner := &waitingOptionsOwner{stopFixture: stopFixture{task: task}, started: make(chan struct{})}
	backend := &StableRuntimeBackend{Hub: hub}
	if err = backend.Bind(task, runtime, owner); err != nil {
		t.Fatal(err)
	}
	dispatcher := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: backend}
	connection := &transport.ExperimentalConnection{Dispatcher: dispatcher, Runtime: transport.NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&transport.Server{ProtocolVersion: 21, PrimaryToken: "test-token", Pair: func(context.Context, string) transport.PairDecision { return transport.PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	client, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	_ = client.SetReadDeadline(time.Now().Add(5 * time.Second))
	if err = client.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "test-token", "clientId": task}); err != nil {
		t.Fatal(err)
	}
	var hello map[string]any
	if err = client.ReadJSON(&hello); err != nil {
		t.Fatal(err)
	}
	optionID, stopID := "00000000-0000-4000-8000-000000000003", "00000000-0000-4000-8000-000000000004"
	if err = client.WriteJSON(map[string]any{"type": "request", "requestId": optionID, "sessionId": task, "runtimeId": runtime, "command": map[string]any{"type": "applyOptions", "options": map[string]any{"mode": "ask"}}}); err != nil {
		t.Fatal(err)
	}
	select {
	case <-owner.started:
	case <-time.After(3 * time.Second):
		t.Fatal("options wait did not start")
	}
	if err = client.WriteJSON(map[string]any{"type": "request", "requestId": stopID, "sessionId": task, "runtimeId": runtime, "command": map[string]any{"type": "cancel"}}); err != nil {
		t.Fatal(err)
	}
	optionDone, stopDone := false, false
	for !optionDone || !stopDone {
		var item map[string]any
		if err = client.ReadJSON(&item); err != nil {
			t.Fatal(err)
		}
		if item["type"] != "response" {
			continue
		}
		outcome, _ := item["outcome"].(map[string]any)
		if outcome["status"] != "ok" {
			t.Fatalf("response: %+v", item)
		}
		if item["requestId"] == optionID {
			payload, _ := outcome["payload"].(map[string]any)
			if payload["type"] != "optionsApplied" || payload["applied"] != false {
				t.Fatalf("cancelled options: %+v", item)
			}
			optionDone = true
		}
		if item["requestId"] == stopID {
			stopDone = true
		}
	}
	if owner.calls.Load() != 1 {
		t.Fatalf("stop calls: %d", owner.calls.Load())
	}
}
