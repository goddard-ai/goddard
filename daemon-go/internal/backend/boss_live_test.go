package backend

import (
	"context"
	"encoding/json"
	"errors"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

func TestBossLiveDesktopRequests(t *testing.T) {
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	const session = "20000000-0000-4000-8000-000000000001"
	b := &BossViewBackend{Hub: hub, Enabled: func(context.Context) bool { return true }, Activate: func(context.Context) error { return nil }, WithBossState: func(ctx context.Context, agent, denied string, use func(json.RawMessage) error) error {
		if agent != "" {
			return errors.New(denied)
		}
		return use(json.RawMessage(`{"sessionId":"` + session + `"}`))
	}}
	d := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: b}
	c := &transport.ExperimentalConnection{Dispatcher: d, Runtime: transport.NewRuntimeQueues(d)}
	server := httptest.NewServer(&transport.Server{ProtocolVersion: 21, PrimaryToken: "fixture-token", Pair: func(context.Context, string) transport.PairDecision { return transport.PairDecision{} }, Handle: c.Handle})
	defer server.Close()
	dial := func() *websocket.Conn {
		client := openFixtureClient(t, strings.TrimPrefix(server.URL, "http://"))
		t.Cleanup(func() { client.Close() })
		return client
	}
	a, other := dial(), dial()
	read := func(ws *websocket.Conn, kind string) map[string]any {
		t.Helper()
		var v map[string]any
		if err := ws.ReadJSON(&v); err != nil || (kind != "" && v["type"] != kind) {
			t.Fatalf("wanted %s got %v, %v", kind, v, err)
		}
		return v
	}
	send := func(ws *websocket.Conn, id string, op map[string]any) {
		t.Helper()
		if err := ws.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": session, "runtimeId": session, "command": map[string]any{"type": "boss", "operation": op}}); err != nil {
			t.Fatal(err)
		}
	}
	// Ensure the second socket has subscribed before the first broadcast.
	send(other, session, map[string]any{"type": "speak", "parts": []string{""}})
	if read(other, "response")["outcome"].(map[string]any)["status"] != "error" {
		t.Fatal("empty speech accepted")
	}
	send(a, "20000000-0000-4000-8000-000000000002", map[string]any{"type": "speak", "parts": []string{"  hello  "}})
	response := read(a, "response")
	result := response["outcome"].(map[string]any)["payload"].(map[string]any)["result"].(map[string]any)
	if result["delivered"] != float64(1) {
		t.Fatal(response)
	}
	speech := read(other, "bossSpeechRequested")
	if speech["parts"].([]any)[0] != "hello" || speech["requestId"] == nil {
		t.Fatal(speech)
	}
	send(a, "20000000-0000-4000-8000-000000000003", map[string]any{"type": "browse", "url": "https://example.invalid/test"})
	// Events and RPC replies use separate queues on the originating socket.
	events := map[any]map[string]any{}
	for range 2 {
		msg := read(a, "")
		events[msg["type"]] = msg
	}
	if events["response"] == nil {
		t.Fatal(events)
	}
	for _, msg := range []map[string]any{events["bossBrowseRequested"], read(other, "bossBrowseRequested")} {
		if msg["sessionId"] != session || msg["title"] != nil || msg["url"] != "https://example.invalid/test" || msg["requestId"] != events["bossBrowseRequested"]["requestId"] {
			t.Fatal(msg)
		}
	}
	b.ReadSettings = func() ([]byte, error) { return []byte("{}"), nil }
	hub.BeginRuntime(session, session)
	send(a, "20000000-0000-4000-8000-000000000004", map[string]any{"type": "terminal", "title": " Logs ", "cwd": " /tmp "})
	events = map[any]map[string]any{}
	for range 2 {
		msg := read(a, "")
		events[msg["type"]] = msg
	}
	event := events["event"]["event"].(map[string]any)
	payload := event["payload"].(map[string]any)
	if events["response"]["outcome"].(map[string]any)["status"] != "ok" || event["kind"] != "bossTerminalIntent" || payload["command"] != nil || payload["cwd"] != "/tmp" || payload["title"] != "Logs" {
		t.Fatal(events)
	}
	// Speech shares the ordered event queue, so any leaked intent would arrive first.
	send(a, "20000000-0000-4000-8000-000000000005", map[string]any{"type": "speak", "parts": []string{"done"}})
	read(other, "bossSpeechRequested")
	read(a, "response")
	for kind, op := range map[string]string{
		"speak":  `{"type":"speak","parts":["hello"]}`,
		"browse": `{"type":"browse","url":"https://example.invalid"}`,
	} {
		_, err := b.liveRequest(t.Context(), "employee", kind, json.RawMessage(op))
		if err == nil || !strings.Contains(err.Error(), "only the boss") {
			t.Fatal(err)
		}
	}
	for _, op := range []string{`{"type":"browse","url":"file:///test"}`, `{"type":"browse","url":"javascript:void(0)"}`, `{"type":"browse","url":"https://"}`} {
		if _, err := b.liveRequest(t.Context(), "", "browse", json.RawMessage(op)); err == nil {
			t.Fatal(op)
		}
	}
	long := strings.Repeat("界", 160)
	for _, parts := range [][]string{{long + "a"}, {long, long, long, "!"}, {"1", "2", "3", "4", "5", "6", "7", "8", "9"}} {
		op, _ := json.Marshal(map[string]any{"type": "speak", "parts": parts})
		if _, err := b.liveRequest(t.Context(), "", "speak", op); err == nil {
			t.Fatal("oversize speech accepted")
		}
	}
}

func TestBossTerminalRouting(t *testing.T) {
	h, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	const session = "20000000-0000-4000-8000-000000000001"
	b := &BossViewBackend{Hub: h, Enabled: func(context.Context) bool { return true }, ReadSettings: func() ([]byte, error) { return []byte("{}"), nil }, Activate: func(context.Context) error { return nil }, WithBossState: func(ctx context.Context, agent, denied string, use func(json.RawMessage) error) error {
		if agent != "" && agent != session {
			return errors.New(denied)
		}
		return use(json.RawMessage(`{"sessionId":"` + session + `"}`))
	}}
	request := func(caller, fields string) (json.RawMessage, error) {
		return b.Handle(context.Background(), transport.Request{Command: json.RawMessage(`{"type":"boss","operation":{"type":"terminal",` + fields + `}}`)}, caller)
	}
	const valid = `"title":" Build ","cwd":" /tmp ","command":"fixture"`
	if _, err := request("", valid); err == nil || err.Error() != "the boss session is not running" {
		t.Fatal(err)
	}
	h.BeginRuntime(session, "r")
	subscribe := func() *transport.Subscription {
		sub, err := h.Subscribe(transport.Admission{}, "")
		if err != nil {
			t.Fatal(err)
		}
		return sub
	}
	a, other := subscribe(), subscribe()
	check := func(sub *transport.Subscription, kind string) {
		t.Helper()
		select {
		case msg := <-sub.Messages:
			if msg.Event.Kind != kind || msg.RuntimeID != "r" || msg.SessionID != session {
				t.Fatal(msg)
			}
			if kind == "bossTerminalIntent" && string(msg.Event.Payload) != `{"command":"fixture","cwd":"/tmp","title":"Build"}` {
				t.Fatal(string(msg.Event.Payload))
			}
		default:
			if kind != "" {
				t.Fatal("missing", kind)
			}
		}
	}
	if _, err := request("employee", valid); err == nil || err.Error() != "only the boss can create a user terminal" {
		t.Fatal(err)
	}
	for _, invalid := range []string{`"title":" ","cwd":"/tmp"`, `"title":"a","cwd":" "`, `"title":"a","cwd":"/tmp","command":1`} {
		if _, err := request("", invalid); err == nil {
			t.Fatal(invalid)
		}
	}
	h.EmitBossPrompt(session, "r", transport.DriverEvent{Kind: "promptSubmitted", Payload: json.RawMessage("{}")}, a)
	check(a, "promptSubmitted")
	check(other, "promptSubmitted")
	result, err := request(session, valid)
	if err != nil || !strings.Contains(string(result), `"type":"terminalRequested"`) {
		t.Fatal(string(result), err)
	}
	check(a, "bossTerminalIntent")
	check(other, "")
	replay := subscribe()
	check(replay, "promptSubmitted")
	check(replay, "")
	if !h.RequestBossTerminal(session, json.RawMessage(`{"command":"fixture","cwd":"/tmp","title":"Build"}`), other, false) {
		t.Fatal("human request failed")
	}
	check(other, "bossTerminalIntent")
	check(a, "")
	h.Unsubscribe(a)
	if _, err := request(session, valid); err != nil {
		t.Fatal(err)
	}
	check(other, "bossTerminalIntent")
	check(replay, "bossTerminalIntent")
}

func TestEmployeeAgentScope(t *testing.T) {
	target := &fallbackBackend{}
	ingress := employeeAgentIngress{backend: target, task: "actor", runtime: "runtime", grant: func(ctx context.Context) context.Context { return ctx }}
	request := transport.Request{StableIngress: true, SessionID: "actor", RuntimeID: "runtime"}
	for _, bad := range []string{`{"type":"boss","operation":{"type":"control","action":{"type":"stop"}}}`, `{"type":"agentReadSession"}`, `{"type":"agentComputerUse"}`, `{"type":"boss","operation":{"type":"terminal"}}`, `{"type":"boss","operation":{"type":"reportBlocker","command":"x"}}`} {
		request.Command = json.RawMessage(bad)
		if _, err := ingress.Handle(t.Context(), request, "actor"); err == nil || target.called {
			t.Fatal(bad)
		}
	}
	for _, good := range []string{`{"type":"control","sessionId":"worker","action":{"type":"setPermissions","permissions":{"computerUse":false}}}`, `{"type":"reportBlocker","message":"blocked"}`, `{"type":"previewPlan","plan":"id"}`, `{"type":"readFile","path":"plans/example.md"}`, `{"type":"listFiles","path":"plans"}`} {
		target.called = false
		request.Command = json.RawMessage(`{"type":"boss","operation":` + good + `}`)
		if _, err := ingress.Handle(t.Context(), request, "other"); err == nil || target.called {
			t.Fatal("wrong agent accepted")
		}
		if _, err := ingress.Handle(t.Context(), request, "actor"); err != nil || !target.called {
			t.Fatal(err)
		}
	}
}
