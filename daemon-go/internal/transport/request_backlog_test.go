package transport

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http/httptest"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

// Match waku-server's request_queue_tests with a blocked backend. All commands
// terminate here, including the worktree, friend and provider operations.
type backlogBackend struct {
	started chan string
	release chan struct{}
}

func (b *backlogBackend) Handle(_ context.Context, r Request, _ string) (json.RawMessage, error) {
	var cmd struct {
		Type      string
		Operation struct{ Cwd string }
	}
	if err := json.Unmarshal(r.Command, &cmd); err != nil {
		return nil, err
	}
	switch cmd.Type {
	case "getSettings", "getDaemonStats", "loadTaskState", "hydrateSession", "cancel":
		return json.RawMessage(backlogAck), nil
	case "workspace":
		if cmd.Operation.Cwd == "interactive-worktree" {
			return json.RawMessage(backlogAck), nil
		}
	}
	b.started <- r.RequestID
	<-b.release
	return json.RawMessage(backlogAck), nil
}

const backlogAck = `{"status":"ok","payload":{"type":"ack"}}`

type backlogClient struct {
	t       *testing.T
	conn    *websocket.Conn
	started <-chan string
	release func()
	n       int
}

func newBacklogClient(t *testing.T) *backlogClient {
	t.Helper()
	hub, err := NewHub()
	if err != nil {
		t.Fatal(err)
	}
	b := &backlogBackend{make(chan string, 256), make(chan struct{})}
	d := &Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: b}
	conn := &ExperimentalConnection{Dispatcher: d, Runtime: NewRuntimeQueues(d)}
	srv := httptest.NewServer(&Server{ProtocolVersion: 21, PrimaryToken: "test", Pair: func(context.Context, string) PairDecision { return PairDecision{} }, Handle: conn.Handle})
	t.Cleanup(srv.Close)
	release := sync.OnceFunc(func() { close(b.release) })
	t.Cleanup(release)
	ws, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(srv.URL, "http")+"/v1", nil)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ws.Close() })
	ws.SetReadDeadline(time.Now().Add(5 * time.Second))
	if err = ws.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "test", "clientId": backlogID(1)}); err != nil {
		t.Fatal(err)
	}
	var hello struct{ Type string }
	if err = ws.ReadJSON(&hello); err != nil || hello.Type != "hello" {
		t.Fatalf("hello: %s %v", hello.Type, err)
	}
	return &backlogClient{t, ws, b.started, release, 0}
}

func backlogID(n int) string { return fmt.Sprintf("80000000-0000-4000-8000-%012d", n) }

type backlogRequests map[string]time.Time

func (c *backlogClient) send(pending backlogRequests, command string) string {
	c.t.Helper()
	c.n++
	id := backlogID(c.n)
	pending[id] = time.Now()
	if err := c.conn.WriteJSON(map[string]any{"type": "request", "requestId": id, "sessionId": backlogID(c.n + 1000), "runtimeId": nilRequestID, "command": json.RawMessage(command)}); err != nil {
		c.t.Fatal(err)
	}
	return id
}

func (c *backlogClient) waitStarted(pending backlogRequests, n int, limit time.Duration) {
	c.t.Helper()
	seen := map[string]bool{}
	for i := 0; i < n; i++ {
		select {
		case id := <-c.started:
			if _, ok := pending[id]; !ok || seen[id] {
				c.t.Fatalf("unexpected start %s", id)
			}
			seen[id] = true
		case <-time.After(limit):
			c.t.Fatalf("only %d of %d requests started", i, n)
		}
	}
}

func (c *backlogClient) replies(pending backlogRequests, deadline time.Time) []time.Duration {
	c.t.Helper()
	var samples []time.Duration
	for len(pending) > 0 {
		end := deadline
		if end.IsZero() {
			end = time.Now().Add(time.Second)
		}
		c.conn.SetReadDeadline(end)
		var reply struct {
			Type, RequestID string
			Outcome         struct{ Status string }
		}
		if err := c.conn.ReadJSON(&reply); err != nil {
			c.t.Fatalf("%d outstanding: %v", len(pending), err)
		}
		start, ok := pending[reply.RequestID]
		if !ok || reply.Type != "response" || reply.Outcome.Status != "ok" {
			c.t.Fatalf("unexpected reply: %+v", reply)
		}
		samples = append(samples, time.Since(start))
		delete(pending, reply.RequestID)
	}
	return samples
}

func (c *backlogClient) roundTrip(command string) {
	c.t.Helper()
	pending := backlogRequests{}
	c.send(pending, command)
	c.replies(pending, time.Time{})
}

func workspaceJob(operation string) string {
	return `{"type":"workspace","operation":` + operation + `}`
}

const checkoutJob = `{"type":"inspectCheckoutStatus","cwd":"interactive-worktree"}`
const turnStartJob = `{"type":"captureTurnStart","cwd":"interactive-worktree","session_id":"80000000-0000-4000-8000-000000000001","turn_count":1}`

// The Rust fixtures submit three jobs and wait until the corresponding
// workers are occupied before submitting foreground commands.
var backgroundJobs = map[string]string{
	"archive":       workspaceJob(`{"type":"captureRef","cwd":"held-worktree","git_ref":"refs/waku/session-80000000-0000-4000-8000-000000000001-archive"}`),
	"eligibility":   workspaceJob(`{"type":"inspectArchivePreview","cwd":"held-worktree","eligibility_only":true}`),
	"preview":       workspaceJob(`{"type":"inspectArchivePreview","cwd":"held-worktree","eligibility_only":false}`),
	"remove":        workspaceJob(`{"type":"removeWorktree","path":"held-worktree","force":true}`),
	"turn":          workspaceJob(`{"type":"captureTurn","cwd":"held-worktree","session_id":"80000000-0000-4000-8000-000000000001","turn_count":1,"untouched":false}`),
	"notifications": workspaceJob(`{"type":"listNotifications","all":false}`),
	"pullRequests":  workspaceJob(`{"type":"listPullRequests","cwd":"sidebar-worktree","head_branch":"fixture-0"}`),
	"usage":         `{"type":"fetchPlanUsage","provider":"grok"}`,
	"catalog":       `{"type":"probeProvider","provider":"codex","discoverModels":true,"probeVersion":false}`,
	"version":       `{"type":"probeProvider","provider":"codex","discoverModels":false,"probeVersion":true}`,
	"fetch":         workspaceJob(`{"type":"fetchUpstream","cwd":"repository","base":"main"}`),
	"index":         workspaceJob(`{"type":"listProjectFiles","root":"repository","cap":100,"listing":{"kind":"workingTree"}}`),
	"history":       `{"type":"refreshSessionHistory","windowed":false}`,
	"slash":         workspaceJob(`{"type":"discoverSlashCommands","provider":"amp","project_root":"repository"}`),
	"whistle":       `{"type":"getWhistleStatus"}`,
	"evaluation":    `{"type":"evaluate","state":null,"questions":{}}`,
	"usageHistory":  `{"type":"loadUsageHistory","window":{"trailingDays":7},"projectRoots":[]}`,
}

func TestRequestBacklogResponsiveness(t *testing.T) {
	for name, command := range backgroundJobs {
		t.Run(name, func(t *testing.T) {
			c := newBacklogClient(t)
			blocked := backlogRequests{}
			for i := 0; i < 3; i++ {
				job := command
				if name == "pullRequests" {
					job = strings.Replace(job, "fixture-0", fmt.Sprintf("fixture-%d", i), 1)
				}
				if name == "archive" {
					job = strings.Replace(job, backlogID(1), backlogID(i+1), 1)
				}
				c.send(blocked, job)
			}
			workers := 2
			if name == "whistle" {
				workers = 1
			}
			c.waitStarted(blocked, workers, time.Second)
			switch name {
			case "archive", "eligibility":
				c.roundTrip(workspaceJob(`{"type":"inspectArchivePreview","cwd":"interactive-worktree","eligibility_only":false}`))
				c.roundTrip(workspaceJob(checkoutJob))
				c.roundTrip(workspaceJob(`{"type":"captureRef","cwd":"interactive-worktree","git_ref":"refs/waku/revert-backup-80000000-0000-4000-8000-000000000001-80000000-0000-4000-8000-000000000002"}`))
			case "pullRequests":
				c.roundTrip(workspaceJob(checkoutJob))
			default:
				foreground := backlogRequests{}
				for _, cmd := range []string{workspaceJob(checkoutJob), `{"type":"getSettings"}`, `{"type":"loadTaskState"}`, workspaceJob(turnStartJob)} {
					c.send(foreground, cmd)
				}
				c.replies(foreground, time.Time{})
			}
			c.release()
			c.replies(blocked, time.Time{})
		})
	}
}

func TestRequestVersionsWhileCatalogBusy(t *testing.T) {
	c := newBacklogClient(t)
	blocked := backlogRequests{}
	for i := 0; i < 2; i++ {
		c.send(blocked, strings.Replace(backgroundJobs["catalog"], "codex", "grok", 1))
	}
	c.waitStarted(blocked, 2, time.Second)
	for i := 0; i < 2; i++ {
		id := c.send(blocked, strings.Replace(backgroundJobs["version"], "codex", "grok", 1))
		c.waitStarted(backlogRequests{id: blocked[id]}, 1, time.Second)
	}
	c.release()
	c.replies(blocked, time.Time{})
}

func TestRequestSlowFriendsAndSandbox(t *testing.T) {
	for name, command := range map[string]string{
		"probe":    `{"type":"probeFriend","nodeId":"controlled-peer"}`,
		"request":  `{"type":"sendFriendRequest","code":"controlled-peer","name":"fixture"}`,
		"file":     `{"type":"sendFileToFriend","nodeId":"controlled-peer","path":"fixture"}`,
		"message":  `{"type":"sendMessageToFriend","nodeId":"controlled-peer","text":"fixture"}`,
		"sessions": `{"type":"getFriendSessions","nodeId":"controlled-peer","originUrl":"fixture"}`,
		"watch":    `{"type":"watchFriendSession","nodeId":"controlled-peer","originUrl":"fixture","sessionId":"80000000-0000-4000-8000-000000000001"}`,
		"sandbox":  `{"type":"sandboxSignIn","provider":"codex"}`,
	} {
		t.Run(name, func(t *testing.T) {
			c := newBacklogClient(t)
			const load = `{"type":"loadTaskState"}`
			for i := 0; i < 31; i++ {
				c.roundTrip(load)
			}
			blocked := backlogRequests{}
			for i := 0; i < 4; i++ {
				c.send(blocked, command)
			}
			c.waitStarted(blocked, 4, 2*time.Second)
			id := c.send(blocked, `{"type":"probeProvider","provider":"codex","discoverModels":false,"probeVersion":false}`)
			c.waitStarted(backlogRequests{id: blocked[id]}, 1, 250*time.Millisecond)
			c.roundTrip(`{"type":"getDaemonStats"}`)
			c.roundTrip(`{"type":"hydrateSession","sessionId":"80000000-0000-4000-8000-000000000001"}`)
			controls := backlogRequests{}
			for i := 0; i < 30; i++ {
				c.send(controls, load)
			}
			samples := c.replies(controls, time.Now().Add(900*time.Millisecond))
			c.release()
			c.replies(blocked, time.Time{})
			slices.Sort(samples)
			if samples[28] > 250*time.Millisecond || samples[29] >= time.Second {
				t.Fatalf("p95 %v, max %v", samples[28], samples[29])
			}
		})
	}
}
