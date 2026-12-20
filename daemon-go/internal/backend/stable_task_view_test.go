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

type blockedTaskView struct {
	stopFixture
	started chan struct{}
	release chan struct{}
	polled  chan struct{}
}

func (b *blockedTaskView) TaskViewSnapshot(ctx context.Context, _, _ bool) (map[string]json.RawMessage, bool, error) {
	close(b.started)
	select {
	case <-b.release:
		return map[string]json.RawMessage{"id": json.RawMessage(`"00000000-0000-4000-8000-000000000001"`)}, false, nil
	case <-ctx.Done():
		return nil, false, ctx.Err()
	}
}

func (b *blockedTaskView) PollAndNotify(_ context.Context, _, _, _ uint64, _ func() (string, error), notify func([]storage.StableDriverEvent), _ func() bool) (storage.StablePageResult, error) {
	close(b.polled)
	result := storage.StablePageResult{Committed: true, Events: []storage.StableDriverEvent{{Kind: "textDelta", Payload: json.RawMessage(`"later"`)}}}
	notify(result.Events)
	return result, nil
}

func TestTaskViewSnapshotPrecedesConcurrentRuntimeOutput(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	owner := &blockedTaskView{stopFixture: stopFixture{task: task}, started: make(chan struct{}), release: make(chan struct{}), polled: make(chan struct{})}
	backend := &StableRuntimeBackend{Hub: hub}
	if err := backend.Bind(task, runtime, owner); err != nil {
		t.Fatal(err)
	}
	dispatcher := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: backend}
	connection := &transport.ExperimentalConnection{Dispatcher: dispatcher, Runtime: transport.NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&transport.Server{ProtocolVersion: 21, PrimaryToken: "test-token", Capabilities: transport.HelloCapabilities{DaemonVersion: "test"}, Pair: func(context.Context, string) transport.PairDecision { return transport.PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	conn, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
	if err := conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "test-token", "clientId": task}); err != nil {
		t.Fatal(err)
	}
	var frame struct {
		Type  string                `json:"type"`
		Event transport.DriverEvent `json:"event"`
	}
	if err := conn.ReadJSON(&frame); err != nil || frame.Type != "hello" {
		t.Fatalf("hello: %s %v", frame.Type, err)
	}
	if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": "00000000-0000-4000-8000-000000000003", "sessionId": task, "runtimeId": runtime, "command": map[string]any{"type": "setTaskView", "detail": true, "generation": 1}}); err != nil {
		t.Fatal(err)
	}
	select {
	case <-owner.started:
	case <-time.After(5 * time.Second):
		t.Fatal("snapshot did not start")
	}
	pollDone := make(chan error, 1)
	pollStarted := make(chan struct{})
	go func() {
		close(pollStarted)
		_, err := backend.PollRuntime(context.Background(), task, runtime)
		pollDone <- err
	}()
	<-pollStarted
	select {
	case <-owner.polled:
		t.Fatal("runtime event passed the in-flight snapshot")
	case <-time.After(25 * time.Millisecond):
	}
	close(owner.release)
	if err := <-pollDone; err != nil {
		t.Fatal(err)
	}
	var kinds []string
	for len(kinds) < 2 {
		frame = struct {
			Type  string                `json:"type"`
			Event transport.DriverEvent `json:"event"`
		}{}
		if err := conn.ReadJSON(&frame); err != nil {
			t.Fatal(err)
		}
		if frame.Type == "event" {
			kinds = append(kinds, frame.Event.Kind)
		}
	}
	if kinds[0] != "taskViewSnapshot" || kinds[1] != "textDelta" {
		t.Fatalf("event order: %v", kinds)
	}
}

func TestTaskViewWireValidation(t *testing.T) {
	cases := []struct {
		raw            string
		valid, compact bool
	}{
		{`{"type":"setTaskView","detail":true,"generation":3}`, true, false},
		{`{"type":"setTaskView","detail":false,"generation":0,"payloads":{"kind":"compact"}}`, true, true},
		{`{"type":"setTaskView","detail":false,"generation":1,"payloads":{"kind":"all"}}`, true, false},
		{`{"type":"setTaskView","generation":1}`, false, false},
		{`{"type":"setTaskView","detail":null,"generation":1}`, false, false},
		{`{"type":"setTaskView","detail":true,"generation":-1}`, false, false},
		{`{"type":"setTaskView","detail":true,"generation":1,"generation":2}`, false, false},
		{`{"type":"setTaskView","detail":true,"generation":1,"payloads":null}`, false, false},
		{`{"type":"setTaskView","detail":true,"generation":1,"payloads":{"kind":"other"}}`, false, false},
	}
	for _, c := range cases {
		got, err := parseTaskView(json.RawMessage(c.raw))
		if (err == nil) != c.valid || (err == nil && got.Compact != c.compact) {
			t.Fatalf("%s: %+v %v", c.raw, got, err)
		}
	}
}
