package transport

import (
	"context"
	"github.com/gorilla/websocket"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

func TestShutdownControls(t *testing.T) {
	for _, tc := range []struct {
		token           string
		parent, allowed bool
	}{
		{"secret", false, false}, {"agent", true, false}, {"secret", true, true}, {"paired", true, true},
	} {
		t.Run(tc.token, mapShutdownTest(tc.token, tc.parent, tc.allowed))
	}
}

func mapShutdownTest(token string, parent, allowed bool) func(*testing.T) {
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
