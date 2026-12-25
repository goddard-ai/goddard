package transport

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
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

func TestHistoricalRefreshNegotiationOverWebSocket(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	backend := &connectionBackend{hub: hub}
	dispatcher := &Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: backend}
	connection := &ExperimentalConnection{Dispatcher: dispatcher, Runtime: NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&Server{ProtocolVersion: 21, PrimaryToken: "secret", Capabilities: HelloCapabilities{DaemonVersion: "test"}, Pair: func(context.Context, string) PairDecision { return PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	const id = "00000000-0000-4000-8000-000000000001"
	const session = "00000000-0000-4000-8000-000000000002"
	const runtime = "00000000-0000-4000-8000-000000000003"
	connect := func(capable bool, requestID string) *websocket.Conn {
		t.Helper()
		conn, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { _ = conn.Close() })
		_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
		if err := conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "secret", "clientId": id, "historicalTranscriptInvalidation": capable}); err != nil {
			t.Fatal(err)
		}
		var reply map[string]any
		if err := conn.ReadJSON(&reply); err != nil || reply["type"] != "hello" {
			t.Fatalf("hello: %+v %v", reply, err)
		}
		if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": session, "runtimeId": runtime, "command": map[string]any{"type": "getSettings"}}); err != nil {
			t.Fatal(err)
		}
		seenResponse, seenGap := false, !capable
		for !seenResponse || !seenGap {
			if err := conn.ReadJSON(&reply); err != nil {
				t.Fatalf("subscription barrier: %+v %v", reply, err)
			}
			switch reply["type"] {
			case "response":
				seenResponse = true
			case "replayGap":
				if !capable {
					t.Fatal("legacy client received replay gap")
				}
				seenGap = true
			default:
				t.Fatalf("unexpected subscription message: %+v", reply)
			}
		}
		return conn
	}
	legacy := connect(false, "00000000-0000-4000-8000-000000000004")
	capable := connect(true, "00000000-0000-4000-8000-000000000005")
	hub.BeginRuntime(session, runtime)
	hub.Emit(session, runtime, DriverEvent{Kind: "historicalTranscriptSnapshot", Payload: json.RawMessage(`{"session":{"id":"s","messages":["large transcript"]},"detail":true,"settle":false,"transcriptRevision":42,"historicalUpdates":[{"messageId":"00000000-0000-4000-8000-000000000006","turnId":"00000000-0000-4000-8000-000000000007","messageIndex":7,"nextMessageId":null,"inserted":false,"content":"private text"}]}`)}, false)
	hub.Emit(session, runtime, DriverEvent{Kind: "textDelta", Payload: json.RawMessage(`"successor output"`)}, false)
	var oldEvent, newEvent struct {
		Type     string      `json:"type"`
		Sequence uint64      `json:"sequence"`
		Event    DriverEvent `json:"event"`
	}
	if err := legacy.ReadJSON(&oldEvent); err != nil {
		t.Fatal(err)
	}
	if err := capable.ReadJSON(&newEvent); err != nil {
		t.Fatal(err)
	}
	if oldEvent.Type != "event" || oldEvent.Event.Kind != "taskViewSnapshot" || !bytes.Contains(oldEvent.Event.Payload, []byte("large transcript")) {
		t.Fatalf("legacy refresh: %+v", oldEvent)
	}
	if newEvent.Type != "event" || newEvent.Event.Kind != "transcriptInvalidated" || string(newEvent.Event.Payload) != `{"revision":42,"updates":[{"messageId":"00000000-0000-4000-8000-000000000006","turnId":"00000000-0000-4000-8000-000000000007","inserted":false}]}` || newEvent.Sequence != oldEvent.Sequence {
		t.Fatalf("bounded refresh: %+v", newEvent)
	}
	oldSequence := oldEvent.Sequence
	if err := legacy.ReadJSON(&oldEvent); err != nil {
		t.Fatal(err)
	}
	if err := capable.ReadJSON(&newEvent); err != nil {
		t.Fatal(err)
	}
	if oldEvent.Event.Kind != "textDelta" || newEvent.Event.Kind != "textDelta" || oldEvent.Sequence != oldSequence+1 || newEvent.Sequence != oldEvent.Sequence {
		t.Fatalf("successor output overtook refresh: legacy=%+v capable=%+v", oldEvent, newEvent)
	}
}

func TestExperimentalConnectionDeliversPopulatedQueueEvent(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	dispatcher := &Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: &connectionBackend{hub: hub}}
	connection := &ExperimentalConnection{Dispatcher: dispatcher, Runtime: NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&Server{ProtocolVersion: 21, PrimaryToken: "secret", Pair: func(context.Context, string) PairDecision { return PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	conn, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
	const id = "00000000-0000-4000-8000-000000000001"
	if err = conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "secret", "clientId": id}); err != nil {
		t.Fatal(err)
	}
	var hello map[string]any
	if err = conn.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
		t.Fatalf("hello: %+v %v", hello, err)
	}
	if err = conn.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": id, "runtimeId": id, "command": map[string]any{"type": "getSettings"}}); err != nil {
		t.Fatal(err)
	}
	var barrier map[string]any
	if err = conn.ReadJSON(&barrier); err != nil || barrier["type"] != "response" {
		t.Fatalf("subscription barrier: %+v %v", barrier, err)
	}
	fixture, err := os.ReadFile(filepath.Join("..", "..", "..", "crates", "waku-protocol", "tests", "fixtures", "queued-agent-event.json"))
	if err != nil {
		t.Fatal(err)
	}
	var event DriverEvent
	if err = json.Unmarshal(fixture, &event); err != nil {
		t.Fatal(err)
	}
	var rustClient *exec.Cmd
	var rustErrors bytes.Buffer
	if binary := os.Getenv("GODDARD_RUST_QUEUE_CLIENT"); binary != "" {
		ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
		defer cancel()
		rustClient = exec.CommandContext(ctx, binary, server.Listener.Addr().String())
		rustClient.Env = []string{"PATH=" + os.Getenv("PATH")}
		rustClient.Stderr = &rustErrors
		stdout, err := rustClient.StdoutPipe()
		if err != nil {
			t.Fatal(err)
		}
		if err = rustClient.Start(); err != nil {
			t.Fatal(err)
		}
		defer func() {
			if rustClient != nil {
				_ = rustClient.Process.Kill()
				_ = rustClient.Wait()
			}
		}()
		ready, err := bufio.NewReader(stdout).ReadString('\n')
		if err != nil || strings.TrimSpace(ready) != "ready" {
			t.Fatalf("Rust client did not subscribe: %q %v", ready, err)
		}
	} else {
		t.Log("set GODDARD_RUST_QUEUE_CLIENT to test a connected Rust client")
	}
	hub.BeginRuntime(id, id)
	hub.Emit(id, id, event, true)
	var message struct {
		Type  string      `json:"type"`
		Event DriverEvent `json:"event"`
	}
	if err = conn.ReadJSON(&message); err != nil {
		t.Fatal(err)
	}
	if message.Type != "event" || message.Event.Kind != event.Kind || string(message.Event.Payload) != string(event.Payload) {
		t.Fatalf("queue event changed: %+v", message)
	}
	if rustClient != nil {
		err := rustClient.Wait()
		rustClient = nil
		if err != nil {
			t.Fatalf("Rust client could not decode queue event: %v %s", err, rustErrors.String())
		}
		ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
		defer cancel()
		reconnected := exec.CommandContext(ctx, os.Getenv("GODDARD_RUST_QUEUE_CLIENT"), server.Listener.Addr().String())
		reconnected.Env = []string{"PATH=" + os.Getenv("PATH")}
		output, err := reconnected.CombinedOutput()
		if err != nil || strings.TrimSpace(string(output)) != "ready" {
			t.Fatalf("Rust client could not decode replayed queue event: %q %v", output, err)
		}
		hub.Emit(id, id, event, true)
		resumed := exec.CommandContext(ctx, os.Getenv("GODDARD_RUST_QUEUE_CLIENT"), server.Listener.Addr().String(), hub.epoch)
		resumed.Env = []string{"PATH=" + os.Getenv("PATH")}
		output, err = resumed.CombinedOutput()
		if err != nil || strings.TrimSpace(string(output)) != "ready" {
			t.Fatalf("Rust client could not resume after cursor: %q %v", output, err)
		}
	} else {
		hub.Emit(id, id, event, true)
	}
	for _, tc := range []struct {
		name     string
		epoch    string
		sequence uint64
		want     []uint64
	}{
		{"current cursor", hub.epoch, 1, []uint64{2}},
		{"stale epoch", "00000000-0000-4000-8000-000000000099", 2, []uint64{1, 2}},
		{"already current", hub.epoch, 2, nil},
	} {
		t.Run(tc.name, func(t *testing.T) {
			raw, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
			if err != nil {
				t.Fatal(err)
			}
			defer raw.Close()
			_ = raw.SetReadDeadline(time.Now().Add(5 * time.Second))
			if err = raw.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "secret", "clientId": id,
				"resumeFrom": []any{map[string]any{"sessionId": id, "runtimeId": id, "epoch": tc.epoch, "sequence": tc.sequence}}}); err != nil {
				t.Fatal(err)
			}
			var rawHello map[string]any
			if err = raw.ReadJSON(&rawHello); err != nil || rawHello["type"] != "hello" {
				t.Fatalf("resume hello: %+v %v", rawHello, err)
			}
			var replay struct {
				Type     string      `json:"type"`
				Sequence uint64      `json:"sequence"`
				Event    DriverEvent `json:"event"`
			}
			for _, sequence := range tc.want {
				if err = raw.ReadJSON(&replay); err != nil || replay.Type != "event" || replay.Sequence != sequence || replay.Event.Kind != event.Kind || string(replay.Event.Payload) != string(event.Payload) {
					t.Fatalf("raw replay: %+v %v", replay, err)
				}
			}
			_ = raw.SetReadDeadline(time.Now().Add(200 * time.Millisecond))
			if err = raw.ReadJSON(&replay); err == nil || !os.IsTimeout(err) {
				t.Fatalf("unexpected extra replay or read failure: %+v %v", replay, err)
			}
		})
	}
}

func TestExperimentalConnectionTargetsTerminalIntent(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	dispatcher := &Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: &connectionBackend{hub: hub}}
	connection := &ExperimentalConnection{Dispatcher: dispatcher, Runtime: NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&Server{ProtocolVersion: 21, PrimaryToken: "secret", Pair: func(context.Context, string) PairDecision { return PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	const id = "00000000-0000-4000-8000-000000000001"
	hub.BeginRuntime(id, id)
	connect := func() *websocket.Conn {
		t.Helper()
		conn, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
		if err != nil {
			t.Fatal(err)
		}
		_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
		if err = conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "secret", "clientId": id}); err != nil {
			t.Fatal(err)
		}
		var hello map[string]any
		if err = conn.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
			t.Fatalf("hello: %+v %v", hello, err)
		}
		if err = conn.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": id, "runtimeId": id, "command": map[string]any{"type": "getSettings"}}); err != nil {
			t.Fatal(err)
		}
		var barrier map[string]any
		if err = conn.ReadJSON(&barrier); err != nil || barrier["type"] != "response" {
			t.Fatalf("subscription barrier: %+v %v", barrier, err)
		}
		return conn
	}
	first := connect()
	defer first.Close()
	hub.mu.Lock()
	if len(hub.subscribers) != 1 {
		hub.mu.Unlock()
		t.Fatal("expected one subscriber")
	}
	var targetID uint64
	for targetID = range hub.subscribers {
	}
	hub.mu.Unlock()
	target := &Subscription{id: targetID, owner: hub}
	other := connect()
	defer other.Close()
	for _, payload := range []string{`{"title":"terminal","cwd":"/tmp","command":null}`, `{"title":"terminal","cwd":"/tmp","command":"printf test"}`} {
		if !hub.EmitTo(id, id, DriverEvent{Kind: "bossTerminalIntent", Payload: json.RawMessage(payload)}, target) {
			t.Fatal("targeted event rejected")
		}
		var message struct {
			Type  string      `json:"type"`
			Event DriverEvent `json:"event"`
		}
		if err = first.ReadJSON(&message); err != nil || message.Type != "event" || message.Event.Kind != "bossTerminalIntent" || string(message.Event.Payload) != payload {
			t.Fatalf("target event: %+v %v", message, err)
		}
	}
	assertNoEvent := func(conn *websocket.Conn) {
		t.Helper()
		_ = conn.SetReadDeadline(time.Now().Add(200 * time.Millisecond))
		var message map[string]any
		if err := conn.ReadJSON(&message); err == nil || !os.IsTimeout(err) {
			t.Fatalf("unexpected event or read failure: %+v %v", message, err)
		}
	}
	assertNoEvent(other)
	late := connect()
	defer late.Close()
	assertNoEvent(late)
	if binary := os.Getenv("GODDARD_RUST_QUEUE_CLIENT"); binary != "" {
		hub.mu.Lock()
		before := make(map[uint64]bool, len(hub.subscribers))
		for id := range hub.subscribers {
			before[id] = true
		}
		hub.mu.Unlock()
		ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
		defer cancel()
		child := exec.CommandContext(ctx, binary, server.Listener.Addr().String(), "terminal")
		child.Env = []string{"PATH=" + os.Getenv("PATH")}
		var stderr bytes.Buffer
		child.Stderr = &stderr
		stdout, err := child.StdoutPipe()
		if err != nil {
			t.Fatal(err)
		}
		if err = child.Start(); err != nil {
			t.Fatal(err)
		}
		defer func() {
			if child != nil {
				_ = child.Process.Kill()
				_ = child.Wait()
			}
		}()
		ready, err := bufio.NewReader(stdout).ReadString('\n')
		if err != nil || strings.TrimSpace(ready) != "ready" {
			t.Fatalf("Rust client did not subscribe: %q %v", ready, err)
		}
		hub.mu.Lock()
		var rustID uint64
		added := 0
		for subscriber := range hub.subscribers {
			if !before[subscriber] {
				rustID = subscriber
				added++
			}
		}
		hub.mu.Unlock()
		if added != 1 {
			t.Fatalf("expected one Rust subscriber, found %d", added)
		}
		payload := json.RawMessage(`{"title":"terminal","cwd":"/tmp","command":"printf test"}`)
		if !hub.EmitTo(id, id, DriverEvent{Kind: "bossTerminalIntent", Payload: payload}, &Subscription{id: rustID, owner: hub}) {
			t.Fatal("Rust-targeted event rejected")
		}
		err = child.Wait()
		child = nil
		if err != nil {
			t.Fatalf("Rust client could not decode terminal intent: %v %s", err, stderr.String())
		}
	} else {
		t.Log("set GODDARD_RUST_QUEUE_CLIENT to test a connected Rust client")
	}
}

func TestExperimentalConnectionReleasesOwnershipAfterTransportLoss(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	backend := &connectionBackend{hub: hub}
	dispatcher := &Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: backend}
	connection := &ExperimentalConnection{Dispatcher: dispatcher, Runtime: NewRuntimeQueues(dispatcher)}
	done := make(chan struct{})
	server := httptest.NewServer(&Server{
		ProtocolVersion: 21, PrimaryToken: "secret", Capabilities: HelloCapabilities{DaemonVersion: "test"},
		Pair: func(context.Context, string) PairDecision { return PairDecision{} },
		Handle: func(ctx context.Context, conn *websocket.Conn, admission Admission) {
			defer close(done)
			connection.Handle(ctx, conn, admission)
		},
	})
	defer server.Close()
	conn, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
	const id = "00000000-0000-4000-8000-000000000001"
	if err = conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "secret", "clientId": id}); err != nil {
		t.Fatal(err)
	}
	var hello map[string]any
	if err = conn.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
		t.Fatalf("hello failed: %v", err)
	}
	if err = conn.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": id, "runtimeId": id, "command": map[string]any{"type": "getSettings"}}); err != nil {
		t.Fatal(err)
	}
	var reply map[string]any
	if err = conn.ReadJSON(&reply); err != nil || reply["type"] != "response" || reply["requestId"] != id {
		t.Fatalf("subscription barrier failed: %v", err)
	}
	hub.mu.Lock()
	if len(hub.subscribers) != 1 {
		hub.mu.Unlock()
		t.Fatal("expected one subscriber")
	}
	var subscriberID uint64
	for subscriberID = range hub.subscribers {
	}
	hub.mu.Unlock()
	subscription := &Subscription{id: subscriberID, owner: hub}
	if !hub.ClaimTerminal("terminal", "runtime", subscription, nil) {
		t.Fatal("terminal claim failed")
	}
	if err = conn.UnderlyingConn().Close(); err != nil {
		t.Fatal(err)
	}
	select {
	case <-done:
	case <-time.After(5 * time.Second):
		t.Fatal("connection handler did not stop")
	}
	hub.mu.Lock()
	defer hub.mu.Unlock()
	if len(hub.subscribers) != 0 || len(hub.terminalOwners) != 0 {
		t.Fatal("lost connection retained a subscriber or terminal owner")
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
		Type      string `json:"type"`
		RequestID string `json:"requestId"`
		Outcome   struct {
			Status string `json:"status"`
			Error  struct {
				Message string `json:"message"`
			} `json:"error"`
		} `json:"outcome"`
	}
	if err := conn.ReadJSON(&reply); err != nil || reply.Type != "response" || reply.Outcome.Status != "error" || !strings.Contains(reply.Outcome.Error.Message, "agent credential") {
		t.Fatalf("agent reply %+v %v", reply, err)
	}
	const credentialRequestID = "00000000-0000-4000-8000-000000000004"
	if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": credentialRequestID, "sessionId": session, "runtimeId": runtime, "command": map[string]any{"type": "getInferenceCredential", "provider": "vercelGateway"}}); err != nil {
		t.Fatal(err)
	}
	if err := conn.ReadJSON(&reply); err != nil || reply.Type != "response" || reply.RequestID != credentialRequestID || reply.Outcome.Status != "error" || !strings.Contains(reply.Outcome.Error.Message, "agent credential") {
		t.Fatal("scoped credential request was not rejected")
	}
	if backend.calls.Load() != 0 {
		t.Fatal("disallowed request reached backend")
	}
}

func TestTaskStateChangesReachOtherWebSocketClients(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	dispatcher := &Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: &testBackend{}}
	connection := &ExperimentalConnection{Dispatcher: dispatcher, Runtime: NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&Server{ProtocolVersion: 21, PrimaryToken: "secret", Pair: func(context.Context, string) PairDecision { return PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	connect := func(id string) *websocket.Conn {
		t.Helper()
		conn, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
		if err != nil {
			t.Fatal(err)
		}
		_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
		if err = conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "secret", "clientId": id}); err != nil {
			t.Fatal(err)
		}
		var hello map[string]any
		if err = conn.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
			t.Fatalf("hello: %v %v", hello, err)
		}
		return conn
	}
	source := connect("00000000-0000-4000-8000-000000000001")
	defer source.Close()
	observer := connect("00000000-0000-4000-8000-000000000002")
	defer observer.Close()
	// A request/response on each socket confirms its subscription is installed.
	for i, conn := range []*websocket.Conn{source, observer} {
		id := fmt.Sprintf("00000000-0000-4000-8000-%012d", 10+i)
		if err = conn.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": id, "runtimeId": id, "command": map[string]any{"type": "getSettings"}}); err != nil {
			t.Fatal(err)
		}
		var response map[string]any
		if err = conn.ReadJSON(&response); err != nil || response["type"] != "response" {
			t.Fatalf("barrier: %v %v", response, err)
		}
	}
	id := "00000000-0000-4000-8000-000000000020"
	if err = source.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": id, "runtimeId": id, "command": map[string]any{"type": "setDesktopQueuedPrompt"}}); err != nil {
		t.Fatal(err)
	}
	var notification map[string]any
	if err = observer.ReadJSON(&notification); err != nil || notification["type"] != "taskStateChanged" || notification["revision"] != float64(1) {
		t.Fatalf("other client: %v %v", notification, err)
	}
	var response map[string]any
	if err = source.ReadJSON(&response); err != nil || response["type"] != "response" || response["requestId"] != id {
		t.Fatalf("source: %v %v", response, err)
	}
}
