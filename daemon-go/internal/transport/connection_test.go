package transport

import (
	"context"
	"encoding/json"
	"errors"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

type connectionBackend struct {
	hub   *Hub
	calls atomic.Int32
}

func (b *connectionBackend) Handle(_ context.Context, r Request, _ string) (json.RawMessage, error) {
	b.calls.Add(1)
	var command struct {
		Type string `json:"type"`
	}
	if json.Unmarshal(r.Command, &command) != nil {
		return nil, errors.New("bad command")
	}
	switch command.Type {
	case "start":
		b.hub.Emit(r.SessionID, r.RuntimeID, DriverEvent{Kind: "connected", Payload: json.RawMessage(`null`)}, true)
	case "getSettings":
	default:
		return nil, errors.New("unsupported command")
	}
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}
func TestExperimentalConnectionRoundTrip(t *testing.T) {
	hub, _ := NewHub()
	backend := &connectionBackend{hub: hub}
	dispatcher := &Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: backend}
	connection := &ExperimentalConnection{Dispatcher: dispatcher, Runtime: NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&Server{ProtocolVersion: 21, PrimaryToken: "secret", Capabilities: HelloCapabilities{DaemonVersion: "test"}, Pair: func(context.Context, string) PairDecision { return PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	conn, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
	const id = "00000000-0000-4000-8000-000000000001"
	const session = "00000000-0000-4000-8000-000000000002"
	const runtime = "00000000-0000-4000-8000-000000000003"
	if err := conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "secret", "clientId": id}); err != nil {
		t.Fatal(err)
	}
	var hello map[string]any
	if err := conn.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
		t.Fatalf("hello %+v %v", hello, err)
	}
	request := map[string]any{"type": "request", "requestId": id, "sessionId": session, "runtimeId": runtime, "command": map[string]any{"type": "start"}}
	if err := conn.WriteJSON(request); err != nil {
		t.Fatal(err)
	}
	seenEvent, seenResponse := false, false
	for !seenEvent || !seenResponse {
		var message map[string]any
		if err := conn.ReadJSON(&message); err != nil {
			t.Fatal(err)
		}
		switch message["type"] {
		case "event":
			seenEvent = true
			if message["sequence"] != float64(1) {
				t.Fatalf("event %+v", message)
			}
		case "response":
			seenResponse = true
			if message["requestId"] != id {
				t.Fatalf("response %+v", message)
			}
		default:
			t.Fatalf("unexpected %+v", message)
		}
	}
	if err := conn.WriteJSON(request); err != nil {
		t.Fatal(err)
	}
	var replay map[string]any
	if err := conn.ReadJSON(&replay); err != nil || replay["type"] != "response" {
		t.Fatalf("retry %+v %v", replay, err)
	}
	if backend.calls.Load() != 1 {
		t.Fatalf("retry ran backend %d times", backend.calls.Load())
	}
	bad := map[string]any{"type": "request", "requestId": id, "sessionId": session, "runtimeId": "bad", "command": map[string]any{"type": "getSettings"}}
	if err := conn.WriteJSON(bad); err != nil {
		t.Fatal(err)
	}
	var failure map[string]any
	if err := conn.ReadJSON(&failure); err != nil || failure["type"] != "response" || failure["requestId"] != id {
		t.Fatalf("decode error %+v %v", failure, err)
	}
}

func TestExperimentalConnectionAgentIsolation(t *testing.T) {
	hub, _ := NewHub()
	backend := &connectionBackend{hub: hub}
	dispatcher := &Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: backend}
	connection := &ExperimentalConnection{Dispatcher: dispatcher, Runtime: NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&Server{ProtocolVersion: 21, PrimaryToken: "secret", Credentials: &testCredentials{}, Capabilities: HelloCapabilities{DaemonVersion: "test"}, Pair: func(context.Context, string) PairDecision { return PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	conn, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
	const id = "00000000-0000-4000-8000-000000000001"
	const session = "00000000-0000-4000-8000-000000000002"
	const runtime = "00000000-0000-4000-8000-000000000003"
	if err := conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "agent", "clientId": id}); err != nil {
		t.Fatal(err)
	}
	var hello map[string]any
	if err := conn.ReadJSON(&hello); err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime(session, runtime)
	hub.Emit(session, runtime, DriverEvent{Kind: "secret", Payload: json.RawMessage(`null`)}, true)
	if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": session, "runtimeId": runtime, "command": map[string]any{"type": "getSettings"}}); err != nil {
		t.Fatal(err)
	}
	var reply struct {
		Type    string `json:"type"`
		Outcome struct {
			Status string `json:"status"`
			Error  struct {
				Message string `json:"message"`
			} `json:"error"`
		} `json:"outcome"`
	}
	if err := conn.ReadJSON(&reply); err != nil || reply.Type != "response" || reply.Outcome.Status != "error" || !strings.Contains(reply.Outcome.Error.Message, "agent credential") {
		t.Fatalf("agent reply %+v %v", reply, err)
	}
	if backend.calls.Load() != 0 {
		t.Fatal("disallowed request reached backend")
	}
}
