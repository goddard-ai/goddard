package transport

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
	"time"
)

type navigationBackend struct {
	started chan string
	release chan struct{}
}

func (b navigationBackend) Handle(_ context.Context, r Request, _ string) (json.RawMessage, error) {
	var cmd struct {
		Type      string
		Operation struct{ Type, Root, ID string }
	}
	if err := json.Unmarshal(r.Command, &cmd); err != nil {
		return nil, err
	}
	op := cmd.Operation
	if cmd.Type == "loadTaskState" || cmd.Type == "probeProvider" ||
		(op.Type == "listTree" && op.Root == "held-tree") ||
		(op.Type == "landingJob" && op.ID == nilRequestID) {
		b.started <- r.RequestID
		<-b.release
	}
	return json.RawMessage(backlogAck), nil
}

func navigationClient(t *testing.T, hub *Hub) *backlogClient {
	t.Helper()
	b := navigationBackend{make(chan string, 16), make(chan struct{})}
	d := &Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: b}
	conn := &ExperimentalConnection{Dispatcher: d, Runtime: NewRuntimeQueues(d)}
	srv := httptest.NewServer(&Server{ProtocolVersion: 21, PrimaryToken: "test", Pair: func(context.Context, string) PairDecision { return PairDecision{} }, Handle: conn.Handle})
	t.Cleanup(srv.Close)
	release := sync.OnceFunc(func() { close(b.release) })
	t.Cleanup(release)
	return &backlogClient{t, dialBacklogClient(t, srv.URL, 1), b.started, release, 0}
}

func TestNavigationDuringBulkReplay(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	session, runtime := backlogID(100), backlogID(101)
	hub.BeginRuntime(session, runtime)
	payload, _ := json.Marshal(map[string]string{"text": strings.Repeat("x", 8192)})
	const count = 2048
	for i := 0; i < count; i++ {
		hub.Emit(session, runtime, DriverEvent{Kind: "textDelta", Payload: payload}, true)
	}
	c := navigationClient(t, hub)
	start := time.Now()
	id := c.sendForSession(backlogRequests{}, nilRequestID, fmt.Sprintf(`{"type":"hydrateSession","sessionId":%q}`, session))
	received, before := 0, -1
	var elapsed time.Duration
	for received < count || before < 0 {
		var msg struct {
			Type, RequestID string
			Sequence        int
			Outcome         struct{ Status string }
		}
		if err := c.conn.ReadJSON(&msg); err != nil {
			t.Fatalf("after %d events: %v", received, err)
		}
		switch msg.Type {
		case "event":
			received++
			if msg.Sequence != received {
				t.Fatalf("event %d had sequence %d", received, msg.Sequence)
			}
		case "response":
			if msg.RequestID != id || msg.Outcome.Status != "ok" || before >= 0 {
				t.Fatalf("unexpected response %+v", msg)
			}
			before, elapsed = received, time.Since(start)
		default:
			t.Fatalf("unexpected message %q", msg.Type)
		}
	}
	t.Logf("hydration after %d of %d events in %v", before, received, elapsed)
	if before >= count || elapsed >= 300*time.Millisecond {
		t.Fatal("hydration delayed by replay")
	}
}

func TestNavigationDuringBulkWork(t *testing.T) {
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	c := navigationClient(t, hub)
	blocked := backlogRequests{}
	hold := func(n int, command string) {
		t.Helper()
		batch := backlogRequests{}
		for i := 0; i < n; i++ {
			id := c.sendForSession(batch, nilRequestID, command)
			blocked[id] = batch[id]
		}
		c.waitStarted(batch, n, 2*time.Second)
	}
	check := func(command string, limit time.Duration) {
		t.Helper()
		pending := backlogRequests{}
		deadline := time.Now().Add(limit)
		c.sendForSession(pending, nilRequestID, command)
		c.replies(pending, deadline)
	}
	// Match Rust's three control workers, three heavy workers and two landing polls.
	hold(3, `{"type":"loadTaskState"}`)
	hold(3, `{"type":"probeProvider","provider":"codex","discoverModels":false,"probeVersion":false}`)
	check(workspaceJob(`{"type":"listTree","root":"visible-tree","expanded_paths":[]}`), 300*time.Millisecond)
	hold(1, workspaceJob(`{"type":"listTree","root":"held-tree","expanded_paths":[]}`))
	hydrate := fmt.Sprintf(`{"type":"hydrateSession","sessionId":%q}`, backlogID(101))
	for _, command := range []string{
		workspaceJob(fmt.Sprintf(`{"type":"landingJob","id":%q}`, backlogID(102))),
		workspaceJob(fmt.Sprintf(`{"type":"landingSnapshot","queue_id":%q}`, backlogID(103))),
		workspaceJob(fmt.Sprintf(`{"type":"cancelQueuedLanding","id":%q}`, backlogID(104))),
		hydrate,
		`{"type":"boss","operation":{"type":"open","provider":"codex","model":null,"mode":"autoAcceptEdits"}}`,
		workspaceJob(`{"type":"readTextFile","root":".","relative_path":"report.md"}`),
		workspaceJob(`{"type":"readBinaryFile","root":".","relative_path":"report.pdf"}`),
	} {
		check(command, 300*time.Millisecond)
	}
	hold(2, workspaceJob(fmt.Sprintf(`{"type":"landingJob","id":%q}`, nilRequestID)))
	check(hydrate, 2*time.Second)
	c.release()
	c.replies(blocked, time.Now().Add(2*time.Second))
}
