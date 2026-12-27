package transport

import (
	"context"
	"fmt"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

func TestShutdownControls(t *testing.T) {
	for _, tc := range []struct {
		token           string
		parent, allowed bool
	}{
		{"secret", false, false}, {"agent", true, false}, {"secret", true, true}, {"paired", true, true},
	} {
		t.Run(tc.token, shutdownControlTest(tc.token, tc.parent, tc.allowed))
	}
}

func shutdownControlTest(token string, parent, allowed bool) func(*testing.T) {
	return func(t *testing.T) {
		hub, err := NewHub()
		if err != nil {
			t.Fatal(err)
		}
		d := &Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: &connectionBackend{hub: hub}}
		c := &ExperimentalConnection{Dispatcher: d, Runtime: NewRuntimeQueues(d)}
		stopped, cancel := context.WithCancel(t.Context())
		defer cancel()
		if parent {
			c.Shutdown = cancel
		}
		server := httptest.NewServer(&Server{ProtocolVersion: 21, PrimaryToken: "secret", Credentials: &testCredentials{}, Pair: func(context.Context, string) PairDecision { return PairDecision{} }, Handle: c.Handle})
		defer server.Close()
		ws, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
		if err != nil {
			t.Fatal(err)
		}
		defer ws.Close()
		_ = ws.SetReadDeadline(time.Now().Add(5 * time.Second))
		const id = "00000000-0000-4000-8000-000000000001"
		send := func(msg map[string]any, kind string) map[string]any {
			t.Helper()
			if err := ws.WriteJSON(msg); err != nil {
				t.Fatal(err)
			}
			if kind == "" {
				return nil
			}
			var reply map[string]any
			if err := ws.ReadJSON(&reply); err != nil || reply["type"] != kind {
				t.Fatalf("expected %s, got %v: %v", kind, reply, err)
			}
			return reply
		}
		send(map[string]any{"type": "hello", "protocolVersion": 21, "token": token, "clientId": id}, "hello")
		if !parent || token != "secret" {
			reply := send(map[string]any{"type": "prepareIdleShutdown", "requestId": id}, "idleShutdown")
			if value, ok := reply["fence"]; !ok || value != nil || reply["requestId"] != id || reply["committed"] != false {
				t.Fatal(reply)
			}
		}
		send(map[string]any{"type": "releaseIdleShutdown", "fence": id}, "")
		reply := send(map[string]any{"type": "commitIdleShutdown", "requestId": id, "fence": id}, "idleShutdown")
		if reply["fence"] != id || reply["requestId"] != id || reply["committed"] != false {
			t.Fatal(reply)
		}
		if allowed {
			send(map[string]any{"type": "shutdown"}, "shuttingDown")
			select {
			case <-stopped.Done():
			case <-time.After(3 * time.Second):
				t.Fatal("shutdown never signaled")
			}
		} else {
			reply = send(map[string]any{"type": "shutdown"}, "rejected")
			if reply["message"] != "daemon shutdown is managed by its service owner" || stopped.Err() != nil {
				t.Fatal(reply)
			}
			send(map[string]any{"type": "prepareIdleShutdown", "requestId": id}, "idleShutdown")
		}
	}
}

func TestIdleShutdownGate(t *testing.T) {
	idle := true
	g := &IdleShutdownGate{Idle: func() bool { return idle }}
	a, b := &shutdownOwner{}, &shutdownOwner{}
	release, err := g.Enter()
	if err != nil {
		t.Fatal(err)
	}
	if g.prepare(a, "1") != nil {
		t.Fatal("prepared during active work")
	}
	release()
	token := g.prepare(a, "1")
	if token == nil || *g.prepare(a, "1") != *token || g.prepare(b, "1") != nil || g.prepare(a, "2") != nil {
		t.Fatal("lease ownership or idempotency")
	}
	g.release(b, "")
	g.release(a, "wrong")
	if g.commit(b, *token) || g.commit(a, "wrong") {
		t.Fatal("wrong owner or token")
	}
	if _, err := g.Enter(); err == nil {
		t.Fatal("admitted work through fence")
	}
	idle = false
	if g.commit(a, *token) || g.prepare(a, "1") != nil {
		t.Fatal("committed with new work")
	}
	idle = true
	token = g.prepare(a, "2")
	if token == nil {
		t.Fatal("did not clear failed lease")
	}
	g.deadline = time.Now().Add(-time.Second)
	if g.commit(a, *token) {
		t.Fatal("expired lease committed")
	}
	if g.prepare(b, "3") == nil {
		t.Fatal("lease blocked after expiry")
	}
	g.release(b, "")
	token = g.prepare(a, "4")
	if token == nil || !g.commit(a, *token) || !g.commit(a, *token) {
		t.Fatal("commit failed")
	}
	g.release(a, "")
	if _, err := g.Enter(); err == nil || g.prepare(a, "5") != nil {
		t.Fatal("committed gate reopened")
	}
}

func TestIdleShutdownDisconnect(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	d := &Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: &connectionBackend{hub: hub}}
	c := &ExperimentalConnection{Dispatcher: d, Runtime: NewRuntimeQueues(d), Shutdown: func() { t.Error("unexpected shutdown") }, IdleGate: &IdleShutdownGate{Idle: func() bool { return true }}}
	server := httptest.NewServer(&Server{ProtocolVersion: 21, PrimaryToken: "secret", Pair: func(context.Context, string) PairDecision { return PairDecision{} }, Handle: c.Handle})
	defer server.Close()
	const id = "00000000-0000-4000-8000-000000000001"
	exchange := func(ws *websocket.Conn, msg map[string]any) map[string]any {
		t.Helper()
		if err := ws.WriteJSON(msg); err != nil {
			t.Fatal(err)
		}
		var response map[string]any
		if err := ws.ReadJSON(&response); err != nil {
			t.Fatal(err)
		}
		return response
	}
	dial := func() *websocket.Conn {
		ws, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { ws.Close() })
		_ = ws.SetReadDeadline(time.Now().Add(4 * time.Second))
		if reply := exchange(ws, map[string]any{"type": "hello", "protocolVersion": 21, "token": "secret", "clientId": id}); reply["type"] != "hello" {
			t.Fatal(reply)
		}
		return ws
	}
	first, second := dial(), dial()
	prepare := map[string]any{"type": "prepareIdleShutdown", "requestId": id}
	token := exchange(first, prepare)["fence"]
	if token == nil || exchange(second, prepare)["fence"] != nil {
		t.Fatal("lease was not bound to one connection")
	}
	if exchange(second, map[string]any{"type": "commitIdleShutdown", "requestId": id, "fence": token})["committed"] != false {
		t.Fatal("second connection committed lease")
	}
	first.Close()
	deadline := time.Now().Add(2 * time.Second)
	for {
		fence := exchange(second, prepare)["fence"]
		if fence != nil {
			if token == fence {
				t.Fatal("reused disconnected lease")
			}
			if err := second.WriteJSON(map[string]any{"type": "releaseIdleShutdown", "fence": fence}); err != nil {
				t.Fatal(err)
			}
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("disconnect did not release lease")
		}
		time.Sleep(time.Millisecond)
	}
	reply := exchange(second, map[string]any{"type": "request", "requestId": id, "sessionId": id, "runtimeId": id, "command": map[string]any{"type": "getSettings"}})
	if !strings.Contains(fmt.Sprint(reply["outcome"]), "status:ok") {
		t.Fatal(reply)
	}
}
