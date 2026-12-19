package transport

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"net/http/httptest"
	"os"
	"os/exec"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

// Capture what reaches the handler and return a fixed response. This exercises
// the real transport without executing the command or its side effects.
type wireExchangeBackend struct {
	received chan Request
	outcomes map[string]json.RawMessage
}

func (b *wireExchangeBackend) Handle(_ context.Context, r Request, agent string) (json.RawMessage, error) {
	var command struct{ Type string }
	if err := json.Unmarshal(r.Command, &command); err != nil {
		return nil, err
	}
	if strings.HasPrefix(command.Type, "agent") != (agent == "task-id") {
		return nil, fmt.Errorf("wrong agent scope for %s", command.Type)
	}
	select {
	case b.received <- r:
	default:
		return nil, fmt.Errorf("unexpected dispatch for %s", command.Type)
	}
	return b.outcomes[r.RequestID], nil
}

func TestRustCommandExchangesThroughWebSocket(t *testing.T) {
	binary := os.Getenv("GODDARD_DRIVER_WIRE_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_DRIVER_WIRE_ORACLE to the Rust driver wire oracle")
	}
	// Fork and rewind require protocol 20 or newer. Negotiate with the
	// version advertised by the same Rust build that decodes the exchanges.
	fixtures, err := exec.CommandContext(t.Context(), binary, "client").Output()
	if err != nil {
		t.Fatal(err)
	}
	var client struct{ Hello struct{ ProtocolVersion int } }
	if err := json.Unmarshal(fixtures, &client); err != nil {
		t.Fatal(err)
	}
	version := client.Hello.ProtocolVersion
	if version < 20 {
		t.Fatalf("Rust protocol %d predates fork and rewind", version)
	}
	const ack = `{"type":"ack"}`
	cases := []struct{ command, payload string }{
		{`{"type":"forkSessionFromResponse","turnCount":7}`, ack},
		{`{"type":"rewindSessionToMessage","turnCount":4}`, ack},
		{`{"type":"listProviderSessions","provider":"codex","limit":250}`, ack},
		{`{"type":"loadProviderSession","cursor":{"provider":"codex","threadId":"01900000-0000-7000-8000-000000000001"},"cwd":"/tmp/project"}`, ack},
		{`{"type":"agentReadSession","taskId":"00000000-0000-0000-0000-00000000002a","turn":3}`, ack},
		{`{"type":"agentReadSession","threadId":"thread-9","provider":"claude"}`, ack},
		{`{"type":"agentMergeSubmit"}`, `{"type":"agentMergeSubmitted","sha":"0123456789abcdef"}`},
		{`{"type":"agentComputerUseRun","request":{"url":"https://example.test/form","goal":"Fill and verify the form","values":{"Email":"a@example.test"},"verify":{"textContains":["Saved"],"fields":{}},"maxActions":8,"timeoutMs":30000}}`, ack},
		{`{"type":"transcribe","pcm":[-8,0,9],"language":"en","keywords":"Goddard"}`, `{"type":"transcription","text":"hello world","language":"en","words":[{"word":"hello","start":0,"end":0.4,"probability":0.98}]}`},
		{`{"type":"writeTerminal","data":"AAEC/w=="}`, ack},
		{`{"type":"readBlob","reference":"waku-blob:fixture"}`, `{"type":"blobData","bytes":"AAEC/w=="}`},
	}
	type exchange [2]json.RawMessage
	encode := func(v any) json.RawMessage {
		t.Helper()
		raw, err := json.Marshal(v)
		if err != nil {
			t.Fatal(err)
		}
		return raw
	}
	rust := func(pairs []exchange) []exchange {
		t.Helper()
		cmd := exec.CommandContext(t.Context(), binary, "exchanges")
		cmd.Stdin = bytes.NewReader(encode(pairs))
		out, err := cmd.CombinedOutput()
		if err != nil {
			t.Fatalf("Rust exchanges: %v: %s", err, out)
		}
		var restored []exchange
		if err := json.Unmarshal(out, &restored); err != nil {
			t.Fatal(err)
		}
		if len(restored) != len(pairs) {
			t.Fatal("Rust changed exchange count")
		}
		return restored
	}
	const session = "10000000-0000-4000-8000-000000000001"
	const runtime = "20000000-0000-4000-8000-000000000002"
	request := func(r Request) json.RawMessage {
		return encode(map[string]any{"type": "request", "requestId": r.RequestID, "sessionId": r.SessionID, "runtimeId": r.RuntimeID, "command": r.Command})
	}
	backend := &wireExchangeBackend{received: make(chan Request, 1), outcomes: map[string]json.RawMessage{}}
	var inputs []exchange
	for i, tc := range cases {
		id := fmt.Sprintf("30000000-0000-4000-8000-%012d", i)
		req := Request{RequestID: id, SessionID: session, RuntimeID: runtime, Command: json.RawMessage(tc.command)}
		backend.outcomes[id] = encode(map[string]any{"status": "ok", "payload": json.RawMessage(tc.payload)})
		inputs = append(inputs, exchange{request(req), encode(map[string]any{"type": "response", "requestId": id, "outcome": backend.outcomes[id]})})
	}
	canonical := rust(inputs)
	check := func(i int, want, got exchange) {
		t.Helper()
		var a, b [2]any
		if err := json.Unmarshal(encode(want), &a); err != nil {
			t.Fatal(err)
		}
		if err := json.Unmarshal(encode(got), &b); err != nil {
			t.Fatal(err)
		}
		if !reflect.DeepEqual(a, b) {
			t.Fatalf("case %d: expected %s, got %s", i, encode(a), encode(b))
		}
	}
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	d := &Dispatcher{Hub: hub, Backend: backend, Cache: &ResponseCache{}}
	connection := &ExperimentalConnection{Dispatcher: d, Runtime: NewRuntimeQueues(d)}
	server := httptest.NewServer(&Server{ProtocolVersion: 21, PrimaryToken: "fixture", Credentials: &testCredentials{}, Pair: func(context.Context, string) PairDecision { return PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	dial := func(token, id string) *websocket.Conn {
		t.Helper()
		c, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { c.Close() })
		if err := c.SetReadDeadline(time.Now().Add(10 * time.Second)); err != nil {
			t.Fatal(err)
		}
		if err := c.WriteJSON(map[string]any{"type": "hello", "protocolVersion": version, "token": token, "clientId": id}); err != nil {
			t.Fatal(err)
		}
		var hello struct{ Type string }
		if err := c.ReadJSON(&hello); err != nil || hello.Type != "hello" {
			t.Fatalf("hello: %s %v", hello.Type, err)
		}
		return c
	}
	primary := dial("fixture", session)
	agent := dial("agent", runtime)
	var actual []exchange
	for i, pair := range canonical {
		check(i, inputs[i], pair)
		c := primary
		var command struct{ Type string }
		if err := json.Unmarshal([]byte(cases[i].command), &command); err != nil {
			t.Fatal(err)
		}
		if strings.HasPrefix(command.Type, "agent") {
			c = agent
		}
		if err := c.WriteJSON(pair[0]); err != nil {
			t.Fatal(err)
		}
		var reply json.RawMessage
		if err := c.ReadJSON(&reply); err != nil {
			t.Fatal(err)
		}
		select {
		case r := <-backend.received:
			got := exchange{request(r), reply}
			check(i, pair, got)
			// Check byte recovery as well as the literal base64 wire strings.
			switch command.Type {
			case "writeTerminal":
				var write struct{ Data []byte }
				if err := json.Unmarshal(r.Command, &write); err != nil || !bytes.Equal(write.Data, []byte{0, 1, 2, 255}) {
					t.Fatalf("terminal data %v: %v", write.Data, err)
				}
			case "readBlob":
				var response struct {
					Outcome struct{ Payload struct{ Bytes []byte } }
				}
				if err := json.Unmarshal(reply, &response); err != nil || !bytes.Equal(response.Outcome.Payload.Bytes, []byte{0, 1, 2, 255}) {
					t.Fatalf("blob bytes %v: %v", response.Outcome.Payload.Bytes, err)
				}
			}
			actual = append(actual, got)
		default:
			t.Fatalf("case %d did not reach backend: %s", i, reply)
		}
	}
	for i, pair := range rust(actual) {
		check(i, canonical[i], pair)
	}
}
