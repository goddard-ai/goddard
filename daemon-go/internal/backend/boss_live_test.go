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
