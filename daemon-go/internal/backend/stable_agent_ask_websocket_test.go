package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"net/http/httptest"
	"os"
	"os/exec"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

type agentAskCredentials struct{ task string }

func (agentAskCredentials) Paired(string) bool { return false }
func (c agentAskCredentials) AgentTask(token string) (string, bool) {
	return c.task, token == "agent-token"
}

func TestAgentAskWebSocketScopedAgentAndDesktop(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	const id = "00000000-0000-4000-8000-000000000003"
	const askRPC = "00000000-0000-4000-8000-000000000004"
	const answerRPC = "00000000-0000-4000-8000-000000000005"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	backend := &StableRuntimeBackend{Hub: hub, AgentAskEnabled: func() bool { return true }, NewID: func() (string, error) { return id, nil }}
	if err = backend.Bind(task, runtime, &stopFixture{task: task}); err != nil {
		t.Fatal(err)
	}
	dispatcher := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: backend}
	connection := &transport.ExperimentalConnection{Dispatcher: dispatcher, Runtime: transport.NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&transport.Server{ProtocolVersion: 21, PrimaryToken: "primary-token", Credentials: agentAskCredentials{task}, Pair: func(context.Context, string) transport.PairDecision { return transport.PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	connect := func(token string) *websocket.Conn {
		t.Helper()
		conn, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { _ = conn.Close() })
		_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
		if err = conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": token, "clientId": "00000000-0000-4000-8000-000000000006"}); err != nil {
			t.Fatal(err)
		}
		var hello struct {
			Type string `json:"type"`
		}
		if err = conn.ReadJSON(&hello); err != nil || hello.Type != "hello" {
			t.Fatalf("hello: %+v %v", hello, err)
		}
		return conn
	}
	desktop := connect("primary-token")
	agent := connect("agent-token")
	retryAgent := connect("agent-token")
	hub.Emit(task, runtime, transport.DriverEvent{Kind: "turnStarted", Payload: json.RawMessage(`{}`)}, true)
	var started struct {
		Type  string                `json:"type"`
		Event transport.DriverEvent `json:"event"`
	}
	if err = desktop.ReadJSON(&started); err != nil || started.Event.Kind != "turnStarted" {
		t.Fatalf("start: %+v %v", started, err)
	}
	askRequest := map[string]any{"type": "request", "requestId": askRPC, "sessionId": "00000000-0000-0000-0000-000000000000", "runtimeId": "00000000-0000-0000-0000-000000000000", "command": map[string]any{"type": "agentAsk", "questions": []any{map[string]any{"id": "q", "header": "Decision", "question": "Proceed?"}}}}
	if err = agent.WriteJSON(askRequest); err != nil {
		t.Fatal(err)
	}
	var opened struct {
		Type      string                `json:"type"`
		SessionID string                `json:"sessionId"`
		RuntimeID string                `json:"runtimeId"`
		Event     transport.DriverEvent `json:"event"`
	}
	if err = desktop.ReadJSON(&opened); err != nil || opened.Event.Kind != "userInputRequested" || opened.SessionID != task || opened.RuntimeID != runtime {
		t.Fatalf("question: %+v %v", opened, err)
	}
	if err = retryAgent.WriteJSON(askRequest); err != nil {
		t.Fatal(err)
	}
	if err = desktop.WriteJSON(map[string]any{"type": "request", "requestId": answerRPC, "sessionId": task, "runtimeId": runtime, "command": map[string]any{"type": "respondUserInput", "requestId": "agent-ask-" + id, "answers": []any{map[string]any{"questionId": "q", "answers": []string{"yes"}}}}}); err != nil {
		t.Fatal(err)
	}
	settled, ack := false, false
	var settlement transport.DriverEvent
	for !settled || !ack {
		var frame struct {
			Type      string                `json:"type"`
			RequestID string                `json:"requestId"`
			Event     transport.DriverEvent `json:"event"`
			Outcome   json.RawMessage       `json:"outcome"`
		}
		if err = desktop.ReadJSON(&frame); err != nil {
			t.Fatal(err)
		}
		if frame.Type == "event" && frame.Event.Kind == "requestSettled" {
			settled = true
			settlement = frame.Event
		}
		if frame.Type == "response" && frame.RequestID == answerRPC && strings.Contains(string(frame.Outcome), `"type":"ack"`) {
			ack = true
		}
	}
	var reply struct {
		Type      string          `json:"type"`
		RequestID string          `json:"requestId"`
		Outcome   json.RawMessage `json:"outcome"`
	}
	if err = agent.ReadJSON(&reply); err != nil || reply.Type != "response" || reply.RequestID != askRPC || !strings.Contains(string(reply.Outcome), `"type":"agentAskResult"`) || !strings.Contains(string(reply.Outcome), `"answers":["yes"]`) {
		t.Fatalf("agent response: %+v %v", reply, err)
	}
	var retryReply struct {
		Type      string          `json:"type"`
		RequestID string          `json:"requestId"`
		Outcome   json.RawMessage `json:"outcome"`
	}
	if err = retryAgent.ReadJSON(&retryReply); err != nil || retryReply.Type != reply.Type || retryReply.RequestID != reply.RequestID || !bytes.Equal(retryReply.Outcome, reply.Outcome) {
		t.Fatalf("retry response: %+v %v", retryReply, err)
	}
	if oracle := os.Getenv("GODDARD_DRIVER_WIRE_ORACLE"); oracle != "" {
		events, err := json.Marshal([]transport.DriverEvent{opened.Event, settlement})
		if err != nil {
			t.Fatal(err)
		}
		cmd := exec.Command(oracle, "events")
		cmd.Stdin = bytes.NewReader(events)
		if output, err := cmd.CombinedOutput(); err != nil {
			t.Fatalf("Rust rejected agent events: %v: %s", err, output)
		}
		ask := map[string]any{"type": "request", "requestId": askRPC, "sessionId": "00000000-0000-0000-0000-000000000000", "runtimeId": "00000000-0000-0000-0000-000000000000", "command": map[string]any{"type": "agentAsk", "questions": []any{map[string]any{"id": "q", "header": "Decision", "question": "Proceed?"}}}}
		exchange, err := json.Marshal([]any{[]any{ask, map[string]any{"type": "response", "requestId": reply.RequestID, "outcome": reply.Outcome}}})
		if err != nil {
			t.Fatal(err)
		}
		cmd = exec.Command(oracle, "exchanges")
		cmd.Stdin = bytes.NewReader(exchange)
		if output, err := cmd.CombinedOutput(); err != nil {
			t.Fatalf("Rust rejected agent exchange: %v: %s", err, output)
		}
	}
}
