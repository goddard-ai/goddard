//go:build darwin || linux

package backend

import (
	"context"
	"net"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

type resourceTestCredentials struct{ task string }

func (c resourceTestCredentials) Paired(string) bool { return false }
func (c resourceTestCredentials) AgentTask(token string) (string, bool) {
	return c.task, token == "agent-fixture-token"
}

func TestResourceWebSocketRejectsForgedAcquireTask(t *testing.T) {
	const task = "10000000-0000-4000-8000-000000000001"
	var resolved atomic.Bool
	backend := &ResourcesBackend{IsBoss: func(string) bool { return false }, Resolve: func(context.Context, string, string) (*resourcebroker.TurnOwner, uint32, func(context.Context, string) (string, error), func(), error) {
		resolved.Store(true)
		return nil, 0, nil, func() {}, nil
	}}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	dispatcher := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: backend}
	connection := &transport.ExperimentalConnection{Dispatcher: dispatcher, Runtime: transport.NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&transport.Server{
		ProtocolVersion: 21, PrimaryToken: "primary-fixture-token", Credentials: resourceTestCredentials{task: task},
		Pair: func(context.Context, string) transport.PairDecision { return transport.PairDecision{} }, Handle: connection.Handle,
	})
	defer server.Close()
	for _, tc := range []struct{ name, token, requestID string }{
		{"agent", "agent-fixture-token", "10000000-0000-4000-8000-000000000002"},
		{"primary", "primary-fixture-token", "10000000-0000-4000-8000-000000000003"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			requestID := tc.requestID
			client, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
			if err != nil {
				t.Fatal(err)
			}
			defer client.Close()
			if err := client.SetReadDeadline(time.Now().Add(5 * time.Second)); err != nil {
				t.Fatal(err)
			}
			if err := client.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": tc.token, "clientId": task}); err != nil {
				t.Fatal(err)
			}
			var hello struct {
				Type string `json:"type"`
			}
			if err := client.ReadJSON(&hello); err != nil || hello.Type != "hello" {
				t.Fatalf("hello: %+v %v", hello, err)
			}
			for _, id := range []string{"00000000-0000-0000-0000-000000000000", requestID} {
				if err := client.WriteJSON(map[string]any{
					"type": "request", "requestId": id, "sessionId": task, "runtimeId": task,
					"command": map[string]any{"type": "agentResources", "operation": map[string]any{
						"action": "acquire", "resources": map[string]any{"native_builds": 1}, "purpose": "test", "holder_pid": 42,
						"task": "20000000-0000-4000-8000-000000000002",
					}},
				}); err != nil {
					t.Fatal(err)
				}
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
			if err := client.ReadJSON(&reply); err != nil {
				t.Fatal(err)
			}
			if reply.Type != "response" || reply.RequestID != requestID || reply.Outcome.Status != "error" || !strings.Contains(reply.Outcome.Error.Message, "unknown field") || !strings.Contains(reply.Outcome.Error.Message, "task") || resolved.Load() {
				t.Fatalf("forged task reached authority or returned wrong response: %+v", reply)
			}
			t.Logf("malformed request error: %s", reply.Outcome.Error.Message)
			if err := client.SetReadDeadline(time.Now().Add(200 * time.Millisecond)); err != nil {
				t.Fatal(err)
			}
			if _, _, err := client.ReadMessage(); err == nil {
				t.Fatal("nil-ID request received an additional response")
			} else if timeout, ok := err.(net.Error); !ok || !timeout.Timeout() {
				t.Fatalf("connection closed unexpectedly: %v", err)
			}
		})
	}
}
