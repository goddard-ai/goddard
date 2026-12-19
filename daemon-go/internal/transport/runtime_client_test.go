package transport

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"net/http/httptest"
	"os"
	"os/exec"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

// Match waku-server's TestBackend. Only the backend runtime table survives
// a server replacement. Replay and connection state belong to the transport.
type clientRuntimeBackend struct {
	hub      *Hub
	runtimes *sync.Map
}

func (b clientRuntimeBackend) Handle(_ context.Context, r Request, _ string) (json.RawMessage, error) {
	var cmd struct{ Type, Prompt string }
	if err := json.Unmarshal(r.Command, &cmd); err != nil {
		return nil, err
	}
	switch cmd.Type {
	case "getSettings":
		return json.RawMessage(`{"status":"ok","payload":{"type":"settings","settings":{}}}`), nil
	case "start":
		b.runtimes.Store(r.SessionID, r.RuntimeID)
		b.hub.Emit(r.SessionID, r.RuntimeID, DriverEvent{Kind: "connected", Payload: json.RawMessage(`{}`)}, true)
		return json.RawMessage(`{"status":"ok","payload":{"type":"started","supportsSteer":true,"supportsUserInputActions":false}}`), nil
	case "attachSession":
		runtime, _ := b.runtimes.Load(r.SessionID)
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "sessionRuntime", "runtimeId": runtime, "supportsSteer": true, "supportsUserInputActions": false}})
	case "prompt":
		payload, _ := json.Marshal(cmd.Prompt)
		b.hub.Emit(r.SessionID, r.RuntimeID, DriverEvent{Kind: "textDelta", Payload: payload}, true)
	case "closeSession":
		b.runtimes.Delete(r.SessionID)
	default:
		return nil, fmt.Errorf("unexpected command %q", cmd.Type)
	}
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}

func TestRustRuntimeClient(t *testing.T) {
	binary := os.Getenv("GODDARD_RUST_QUEUE_CLIENT")
	if binary == "" {
		t.Skip("set GODDARD_RUST_QUEUE_CLIENT to the Rust queue_event_probe example")
	}
	t.Run("runtime", func(t *testing.T) { runRuntimeClient(t, binary, "runtime") })
	t.Run("late", func(t *testing.T) { runRuntimeClient(t, binary, "late") })
	t.Run("reconnect", func(t *testing.T) { runRuntimeClient(t, binary, "reconnect") })
}

func runRuntimeClient(t *testing.T, binary, scenario string) {
	var runtimes sync.Map
	var active atomic.Pointer[ExperimentalConnection]
	replace := func() {
		hub, err := NewHub()
		if err != nil {
			t.Fatal(err)
		}
		d := &Dispatcher{Hub: hub, Cache: &ResponseCache{}, Backend: clientRuntimeBackend{hub, &runtimes}}
		active.Store(&ExperimentalConnection{Dispatcher: d, Runtime: NewRuntimeQueues(d)})
	}
	replace()
	var first atomic.Pointer[websocket.Conn]
	commit := "abc1234"
	server := httptest.NewServer(&Server{
		ProtocolVersion: 21,
		PrimaryToken:    "secret",
		Capabilities:    HelloCapabilities{DaemonVersion: "0.1.0", DaemonCommit: &commit},
		Pair:            func(context.Context, string) PairDecision { return PairDecision{} },
		Handle: func(ctx context.Context, conn *websocket.Conn, a Admission) {
			handler := active.Load()
			first.CompareAndSwap(nil, conn)
			handler.Handle(ctx, conn, a)
		},
	})
	defer server.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, binary, server.Listener.Addr().String(), scenario)
	cmd.Env = []string{"PATH=" + os.Getenv("PATH")}
	var stderr bytes.Buffer
	cmd.Stderr = &stderr
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	if scenario == "reconnect" {
		line, err := bufio.NewReader(stdout).ReadString('\n')
		if err != nil || line != "ready\n" {
			cancel()
			_ = cmd.Wait()
			t.Fatalf("runtime not ready: %q %v %s", line, err, stderr.String())
		}
		replace()
		_ = first.Load().UnderlyingConn().Close()
	}
	if err = cmd.Wait(); err != nil {
		t.Fatalf("Rust client: %v %s", err, stderr.String())
	}
}
