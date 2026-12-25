package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"net/http/httptest"
	"os"
	"os/exec"
	"strings"
	"sync/atomic"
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

func (b *blockedTaskView) RecoveryProviderRequests(context.Context) ([]storage.StableRequestEvent, error) {
	return []storage.StableRequestEvent{{Kind: "permission", Payload: json.RawMessage(`{"requestId":"pending","title":"Approve","detail":"","options":[]}`)}}, nil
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

func TestRecoveryWindowPrecedesConcurrentRuntimeOutput(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	live, err := storage.LoadLiveSessions(context.Background(), db)
	if err != nil {
		t.Fatal(err)
	}
	before, columns, err := live.BeginSessionUpdate(context.Background(), task)
	if err != nil {
		t.Fatal(err)
	}
	candidate := make(map[string]json.RawMessage, len(before))
	for key, value := range before {
		candidate[key] = value
	}
	messages := fixtureMessages(false, false)
	messages[0].(map[string]any)["content"] = "recovery window marker"
	candidate["messages"], _ = json.Marshal(messages)
	candidate["runtime_event_cursor"] = json.RawMessage(`{"runtime_id":"` + runtime + `","epoch":"00000000-0000-4000-8000-000000000099","sequence":999}`)
	if err := live.StageSessionUpdate(before, candidate, columns); err != nil {
		t.Fatal(err)
	}
	windows := &TranscriptWindowBackend{DB: db, Flush: live.FlushSession, Convert: func(ctx context.Context, id string) (bool, error) { return storage.ConvertTranscript(ctx, db, id) }}
	owner := &blockedTaskView{stopFixture: stopFixture{task: task}, started: make(chan struct{}), release: make(chan struct{}), polled: make(chan struct{})}
	t.Cleanup(func() {
		select {
		case <-owner.release:
		default:
			close(owner.release)
		}
	})
	backend := &StableRuntimeBackend{Hub: hub, RecoveryWindow: func(ctx context.Context, req storage.TranscriptWindowRequest) (*storage.TranscriptWindow, error) {
		if req.SessionID != task || req.Target.Kind != "latest" || !req.DeferNavigation || req.MetadataBudget == nil || *req.MetadataBudget != 512<<10 {
			return nil, errors.New("unexpected recovery request")
		}
		close(owner.started)
		select {
		case <-owner.release:
			return windows.ReadWindow(ctx, req)
		case <-ctx.Done():
			return nil, ctx.Err()
		}
	}}
	if err := backend.Bind(task, runtime, owner); err != nil {
		t.Fatal(err)
	}
	// This fixture supplies already-replayed hub state directly.
	backend.routes[task].recoveryReady = true
	backend.routes[task].pump = &runtimeEventPump{ctx: context.Background()}
	dispatcher := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: backend}
	connection := &transport.ExperimentalConnection{Dispatcher: dispatcher, Runtime: transport.NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&transport.Server{ProtocolVersion: 21, PrimaryToken: "test-token", Pair: func(context.Context, string) transport.PairDecision { return transport.PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	conn, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
	if err := conn.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "test-token", "clientId": task, "historicalTranscriptInvalidation": true}); err != nil {
		t.Fatal(err)
	}
	var frame struct {
		Type     string                `json:"type"`
		Event    transport.DriverEvent `json:"event"`
		Sequence uint64                `json:"sequence"`
	}
	if err := conn.ReadJSON(&frame); err != nil || frame.Type != "hello" {
		t.Fatalf("hello: %s %v", frame.Type, err)
	}
	if err := conn.ReadJSON(&frame); err != nil || frame.Type != "replayGap" {
		t.Fatalf("initial gap: %s %v", frame.Type, err)
	}
	hub.Emit(task, runtime, transport.DriverEvent{Kind: "permission", Payload: json.RawMessage(`{"requestId":"pending","title":"Approve","detail":"","options":[]}`)}, true)
	if err := conn.ReadJSON(&frame); err != nil || frame.Type != "event" || frame.Event.Kind != "permission" {
		t.Fatalf("initial permission: %+v %v", frame, err)
	}
	hub.Emit(task, runtime, transport.DriverEvent{Kind: "userInputRequested", Payload: json.RawMessage(`{"requestId":"agent-ask-1","questions":[{"id":"q","header":"Decision","question":"Continue?","options":[],"multiSelect":false}]}`)}, true)
	if err := conn.ReadJSON(&frame); err != nil || frame.Type != "event" || frame.Event.Kind != "userInputRequested" {
		t.Fatalf("initial agent question: %+v %v", frame, err)
	}
	if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": "00000000-0000-4000-8000-000000000003", "sessionId": task, "runtimeId": runtime, "command": map[string]any{"type": "setTaskView", "detail": true, "generation": 1, "payloads": map[string]any{"kind": "recoveryWindowWithProviderReset"}}}); err != nil {
		t.Fatal(err)
	}
	select {
	case <-owner.started:
	case <-time.After(5 * time.Second):
		t.Fatal("recovery snapshot did not start")
	}
	pollDone := make(chan error, 1)
	go func() { _, err := backend.PollRuntime(context.Background(), task, runtime); pollDone <- err }()
	select {
	case <-owner.polled:
		t.Fatal("runtime output passed the recovery snapshot")
	case <-time.After(25 * time.Millisecond):
	}
	close(owner.release)
	if err := <-pollDone; err != nil {
		t.Fatal(err)
	}
	var events []struct {
		Kind     string
		Sequence uint64
		Payload  json.RawMessage
	}
	for len(events) < 5 {
		frame = struct {
			Type     string                `json:"type"`
			Event    transport.DriverEvent `json:"event"`
			Sequence uint64                `json:"sequence"`
		}{}
		if err := conn.ReadJSON(&frame); err != nil {
			t.Fatal(err)
		}
		if frame.Type == "event" {
			events = append(events, struct {
				Kind     string
				Sequence uint64
				Payload  json.RawMessage
			}{frame.Event.Kind, frame.Sequence, frame.Event.Payload})
		}
	}
	if events[0].Kind != "taskViewWindow" || events[1].Kind != "taskViewProviderReset" || events[2].Kind != "userInputRequested" || events[3].Kind != "taskViewRecoveryComplete" || events[4].Kind != "textDelta" || events[0].Sequence >= events[1].Sequence || events[1].Sequence >= events[2].Sequence || events[2].Sequence >= events[3].Sequence || events[3].Sequence >= events[4].Sequence {
		t.Fatalf("recovery event order: %+v", events)
	}
	if string(events[1].Payload) != `{"permission":{"requestId":"pending","title":"Approve","detail":"","options":[]},"question":null,"viewGeneration":1}` || string(events[3].Payload) != `{"viewGeneration":1}` {
		t.Fatalf("recovery markers: %s %s", events[1].Payload, events[3].Payload)
	}
	if strings.Contains(string(events[0].Payload), "runtime_event_cursor") || strings.Contains(string(events[0].Payload), "eventCursor") {
		t.Fatalf("saved cursor leaked into recovery watermark: %s", events[0].Payload)
	}
	if !strings.Contains(string(events[0].Payload), "recovery window marker") {
		t.Fatalf("recovery did not include the flushed transcript: %s", events[0].Payload)
	}
	if oracle := os.Getenv("GODDARD_DRIVER_WIRE_ORACLE"); oracle != "" {
		input, err := json.Marshal([]transport.DriverEvent{{Kind: events[0].Kind, Payload: events[0].Payload}, {Kind: events[1].Kind, Payload: events[1].Payload}, {Kind: events[3].Kind, Payload: events[3].Payload}})
		if err != nil {
			t.Fatal(err)
		}
		cmd := exec.Command(oracle, "events")
		cmd.Stdin = bytes.NewReader(input)
		if output, err := cmd.CombinedOutput(); err != nil {
			t.Fatalf("Rust client rejected the Go recovery window: %v: %s", err, output)
		}
	}
}

func TestRecoveryWindowFailsClosed(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	for _, tc := range []struct {
		name             string
		capable          bool
		ready            bool
		stopped          bool
		cancelled        bool
		cancelDuringRead bool
		window           func() *storage.TranscriptWindow
	}{
		{"not negotiated", false, true, false, false, false, nil},
		{"initial replay incomplete", true, false, false, false, false, nil},
		{"pump stopped before cleanup", true, true, true, false, false, nil},
		{"pump cancelled", true, true, false, true, false, nil},
		{"unsettled answer", true, true, false, false, false, nil},
		{"provider cache mismatch", true, true, false, false, false, func() *storage.TranscriptWindow {
			window := storage.EmptyTranscriptWindow(task)
			window.Converted = true
			window.SessionHeader = map[string]json.RawMessage{"id": json.RawMessage(`"` + task + `"`)}
			return window
		}},
		{"pump cancelled while reading", true, true, false, false, true, func() *storage.TranscriptWindow {
			window := storage.EmptyTranscriptWindow(task)
			window.Converted = true
			window.SessionHeader = map[string]json.RawMessage{"id": json.RawMessage(`"` + task + `"`)}
			return window
		}},
		{"missing index", true, true, false, false, false, func() *storage.TranscriptWindow { return nil }},
		{"foreign session", true, true, false, false, false, func() *storage.TranscriptWindow {
			window := storage.EmptyTranscriptWindow(task)
			window.Converted = true
			window.SessionHeader = map[string]json.RawMessage{"id": json.RawMessage(`"00000000-0000-4000-8000-000000000099"`)}
			return window
		}},
		{"oversized metadata", true, true, false, false, false, func() *storage.TranscriptWindow {
			window := storage.EmptyTranscriptWindow(task)
			window.Converted = true
			window.SessionHeader = map[string]json.RawMessage{"id": json.RawMessage(`"` + task + `"`)}
			window.QueuedMessages = []map[string]any{{"content": strings.Repeat("x", 600<<10)}}
			return window
		}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			hub, err := transport.NewHub()
			if err != nil {
				t.Fatal(err)
			}
			var called atomic.Bool
			pumpCtx, cancel := context.WithCancel(context.Background())
			defer cancel()
			backend := &StableRuntimeBackend{Hub: hub, RecoveryWindow: func(context.Context, storage.TranscriptWindowRequest) (*storage.TranscriptWindow, error) {
				called.Store(true)
				if tc.cancelDuringRead {
					cancel()
				}
				if tc.window == nil {
					return nil, nil
				}
				return tc.window(), nil
			}}
			var owner stableStopper = &stopFixture{task: task}
			if tc.name == "unsettled answer" {
				owner = &unresolvedRecoveryOwner{stopFixture: stopFixture{task: task}}
			}
			if err := backend.Bind(task, runtime, owner); err != nil {
				t.Fatal(err)
			}
			backend.routes[task].recoveryReady = tc.ready
			if tc.cancelled {
				cancel()
			}
			backend.routes[task].pump = &runtimeEventPump{ctx: pumpCtx}
			backend.routes[task].pump.stopped.Store(tc.stopped)
			dispatcher := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: backend}
			connection := &transport.ExperimentalConnection{Dispatcher: dispatcher, Runtime: transport.NewRuntimeQueues(dispatcher)}
			server := httptest.NewServer(&transport.Server{ProtocolVersion: 21, PrimaryToken: "test-token", Pair: func(context.Context, string) transport.PairDecision { return transport.PairDecision{} }, Handle: connection.Handle})
			defer server.Close()
			conn, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
			if err != nil {
				t.Fatal(err)
			}
			defer conn.Close()
			_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
			hello := map[string]any{"type": "hello", "protocolVersion": 21, "token": "test-token", "clientId": task}
			if tc.capable {
				hello["historicalTranscriptInvalidation"] = true
			}
			if err := conn.WriteJSON(hello); err != nil {
				t.Fatal(err)
			}
			var frame map[string]any
			if err := conn.ReadJSON(&frame); err != nil || frame["type"] != "hello" {
				t.Fatalf("hello: %+v %v", frame, err)
			}
			if tc.capable {
				if err := conn.ReadJSON(&frame); err != nil || frame["type"] != "replayGap" {
					t.Fatalf("gap: %+v %v", frame, err)
				}
			}
			if tc.name == "provider cache mismatch" {
				hub.Emit(task, runtime, transport.DriverEvent{Kind: "permission", Payload: json.RawMessage(`{"requestId":"stale"}`)}, false)
				if err := conn.ReadJSON(&frame); err != nil || frame["type"] != "event" {
					t.Fatalf("initial permission: %+v %v", frame, err)
				}
			}
			if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": "00000000-0000-4000-8000-000000000003", "sessionId": task, "runtimeId": runtime, "command": map[string]any{"type": "setTaskView", "detail": true, "generation": 1, "payloads": map[string]any{"kind": "recoveryWindow"}}}); err != nil {
				t.Fatal(err)
			}
			if err := conn.ReadJSON(&frame); err != nil {
				t.Fatal(err)
			}
			if tc.name == "provider cache mismatch" {
				event, _ := frame["event"].(map[string]any)
				if frame["type"] != "event" || event["kind"] != "taskViewWindow" {
					t.Fatalf("expected recovery window before refusal: %+v", frame)
				}
				if err := conn.ReadJSON(&frame); err != nil {
					t.Fatal(err)
				}
			}
			outcome, _ := frame["outcome"].(map[string]any)
			if frame["type"] != "response" || outcome["status"] != "error" {
				t.Fatalf("unsafe recovery was accepted: %+v", frame)
			}
			if want := tc.capable && tc.ready && !tc.stopped && !tc.cancelled && tc.name != "unsettled answer"; called.Load() != want {
				t.Fatalf("recovery reader called %v, want %v", called.Load(), want)
			}
		})
	}
}

func TestTaskViewWireValidation(t *testing.T) {
	for _, tc := range []struct {
		kind string
		want bool
	}{{"recoveryWindow", false}, {"recoveryWindowWithProviderReset", true}} {
		interest, err := parseTaskView(json.RawMessage(`{"type":"setTaskView","detail":true,"generation":1,"payloads":{"kind":"` + tc.kind + `"}}`))
		if err != nil || !interest.Recovery || interest.ProviderReset != tc.want {
			t.Fatalf("%s: %+v %v", tc.kind, interest, err)
		}
	}
	cases := []struct {
		raw            string
		valid, compact bool
	}{
		{`{"type":"setTaskView","detail":true,"generation":3}`, true, false},
		{`{"type":"setTaskView","detail":false,"generation":0,"payloads":{"kind":"compact"}}`, true, true},
		{`{"type":"setTaskView","detail":false,"generation":1,"payloads":{"kind":"all"}}`, true, false},
		{`{"type":"setTaskView","detail":true,"generation":1,"payloads":{"kind":"recoveryWindow"}}`, true, true},
		{`{"type":"setTaskView","detail":false,"generation":1,"payloads":{"kind":"recoveryWindow"}}`, false, false},
		{`{"type":"setTaskView","generation":1}`, false, false},
		{`{"type":"setTaskView","detail":null,"generation":1}`, false, false},
		{`{"type":"setTaskView","detail":true,"generation":-1}`, false, false},
		{`{"type":"setTaskView","detail":true,"generation":1,"generation":2}`, false, false},
		{`{"type":"setTaskView","detail":true,"generation":1,"payloads":null}`, false, false},
		{`{"type":"setTaskView","detail":true,"generation":1,"payloads":{"kind":"other"}}`, false, false},
		{`{"type":"setTaskView","detail":true,"generation":1,"payloads":{"kind":"recoveryWindowWithProviderReset"}}`, true, true},
		{`{"type":"setTaskView","detail":false,"generation":1,"payloads":{"kind":"recoveryWindowWithProviderReset"}}`, false, false},
	}
	for _, c := range cases {
		got, err := parseTaskView(json.RawMessage(c.raw))
		if (err == nil) != c.valid || (err == nil && got.Compact != c.compact) {
			t.Fatalf("%s: %+v %v", c.raw, got, err)
		}
	}
}

type settledTaskView struct {
	stopFixture
	card       string
	renameCard string
}

func (o *settledTaskView) TaskViewSnapshot(context.Context, bool, bool) (map[string]json.RawMessage, bool, error) {
	return map[string]json.RawMessage{"id": json.RawMessage(`"00000000-0000-4000-8000-000000000001"`)}, false, nil
}

func (o *settledTaskView) CompletedAgentAsk(_ context.Context, card string) (bool, error) {
	return card == o.card, nil
}

func (o *settledTaskView) CompletedAgentRename(_ context.Context, card string) (bool, error) {
	return card == o.renameCard, nil
}

func TestTaskViewReconcilesExactCommittedAgentQuestion(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	const runtime = "00000000-0000-4000-8000-000000000002"
	const card = "agent-ask-00000000-0000-4000-8000-000000000005"
	const renameCard = "agent-rename-00000000-0000-4000-8000-000000000006"
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	owner := &settledTaskView{stopFixture: stopFixture{task: task}, card: card, renameCard: renameCard}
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
	var hello map[string]any
	if err := conn.ReadJSON(&hello); err != nil || hello["type"] != "hello" {
		t.Fatalf("hello: %v", err)
	}
	if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": "00000000-0000-4000-8000-000000000003", "sessionId": task, "runtimeId": runtime, "command": map[string]any{"type": "setTaskView", "detail": true, "generation": 1, "pendingAgentAsk": card, "pendingAgentRename": renameCard}}); err != nil {
		t.Fatal(err)
	}
	var events []transport.DriverEvent
	for len(events) < 3 {
		var frame struct {
			Type  string                `json:"type"`
			Event transport.DriverEvent `json:"event"`
		}
		if err := conn.ReadJSON(&frame); err != nil {
			t.Fatal(err)
		}
		if frame.Type == "event" {
			events = append(events, frame.Event)
		}
	}
	if events[0].Kind != "taskViewSnapshot" || events[1].Kind != "requestSettled" || string(events[1].Payload) != `{"requestId":"`+card+`"}` || events[2].Kind != "requestSettled" || string(events[2].Payload) != `{"requestId":"`+renameCard+`"}` {
		t.Fatalf("view reconciliation: %+v", events)
	}
}

func TestTaskViewValidatesRetainedAgentQuestion(t *testing.T) {
	for _, tc := range []struct {
		name, command, want string
		valid               bool
	}{
		{"legacy", `{"type":"setTaskView","detail":true,"generation":1}`, "", true},
		{"exact", `{"type":"setTaskView","detail":true,"generation":1,"pendingAgentAsk":"agent-ask-00000000-0000-4000-8000-000000000005"}`, "agent-ask-00000000-0000-4000-8000-000000000005", true},
		{"null", `{"type":"setTaskView","detail":true,"generation":1,"pendingAgentAsk":null}`, "", false},
		{"other request", `{"type":"setTaskView","detail":true,"generation":1,"pendingAgentAsk":"provider-request"}`, "", false},
		{"nil identity", `{"type":"setTaskView","detail":true,"generation":1,"pendingAgentAsk":"agent-ask-00000000-0000-0000-0000-000000000000"}`, "", false},
		{"invalid rename", `{"type":"setTaskView","detail":true,"generation":1,"pendingAgentRename":"agent-rename-invalid"}`, "", false},
		{"null rename", `{"type":"setTaskView","detail":true,"generation":1,"pendingAgentRename":null}`, "", false},
		{"rename in question field", `{"type":"setTaskView","detail":true,"generation":1,"pendingAgentAsk":"agent-rename-00000000-0000-4000-8000-000000000005"}`, "", false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			got, err := parseTaskView(json.RawMessage(tc.command))
			if (err == nil) != tc.valid || tc.valid && got.PendingAgentAsk != tc.want {
				t.Fatalf("interest = %+v, error = %v", got, err)
			}
		})
	}
}
