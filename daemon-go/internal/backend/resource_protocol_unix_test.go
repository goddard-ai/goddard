//go:build darwin || linux

package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

func TestResourceProtocolMatchesRust(t *testing.T) {
	binary := os.Getenv("GODDARD_DRIVER_WIRE_ORACLE")
	if binary == "" {
		t.Skip("set GODDARD_DRIVER_WIRE_ORACLE to the Rust driver wire oracle")
	}
	oracle := func(t *testing.T, mode string, input, output any) {
		t.Helper()
		raw, err := json.Marshal(input)
		if err != nil {
			t.Fatal(err)
		}
		cmd := exec.CommandContext(t.Context(), binary, mode)
		cmd.Stdin = bytes.NewReader(raw)
		out, err := cmd.Output()
		if err != nil {
			t.Fatalf("Rust %s: %v", mode, err)
		}
		if err := json.Unmarshal(out, output); err != nil {
			t.Fatal(err)
		}
	}
	const task = "10000000-0000-4000-8000-000000000001"
	const id = "20000000-0000-4000-8000-000000000002"
	ops := []json.RawMessage{
		json.RawMessage(`{"action":"acquire","resources":{"native_builds":1},"purpose":"test","holder_pid":42}`),
		json.RawMessage(`{"action":"acquire","resources":{"native_builds":1},"purpose":"test","holder_pid":42,"task":"forged"}`),
	}
	const device = "ios:00000000-0000-0000-0000-000000000001"
	reason := "device " + device + " is running outside Goddard"
	row := resourcebroker.Reservation{ID: id, Task: task, Purpose: "simulated test", Resources: resourcebroker.ResourceSet{ResidentDevices: 1, Exclusive: []string{device}}}
	rows := []resourcebroker.Reservation{row, row}
	rows[0].WaitingOn = &reason
	var rust struct {
		Decoded []*struct {
			Action      string
			WaitSeconds uint32 `json:"wait_seconds"`
			Parent      *string
		}
		Titles           []string
		Command, Payload json.RawMessage
	}
	oracle(t, "resources", []any{ops, rows}, &rust)
	t.Run("acquire", func(t *testing.T) {
		if len(rust.Decoded) != 2 || rust.Decoded[0] == nil || rust.Decoded[1] != nil {
			t.Fatal("unexpected Rust acquisition decisions")
		}
		want := rust.Decoded[0]
		got, err := resourcebroker.DecodeOperation(ops[0])
		if err != nil {
			t.Fatal(err)
		}
		if got.Action != want.Action || got.WaitSeconds != want.WaitSeconds || got.WaitSeconds != 600 || want.Parent != nil || got.Parent != "" {
			t.Fatalf("unexpected Go defaults: %+v", got)
		}
		if _, err := resourcebroker.DecodeOperation(ops[1]); err == nil {
			t.Fatal("accepted forged task")
		}
	})
	t.Run("waiting_titles", func(t *testing.T) {
		if len(rust.Titles) != len(rows) {
			t.Fatal("wrong number of Rust titles")
		}
		for i, r := range rows {
			if got := resourceWaitingTitle(r); got != rust.Titles[i] {
				t.Errorf("Go %q, Rust %q", got, rust.Titles[i])
			}
		}
	})
	t.Run("status", func(t *testing.T) {
		broker, err := resourcebroker.New(filepath.Join(t.TempDir(), "broker"))
		if err != nil {
			t.Fatal(err)
		}
		owner, err := resourcebroker.NewTurnOwner(task, broker)
		if err != nil {
			t.Fatal(err)
		}
		backend := &ResourcesBackend{IsBoss: func(string) bool { return false }, Resolve: func(context.Context, string, string) (*resourcebroker.TurnOwner, uint32, func(context.Context, string) (string, error), func(), error) {
			return owner, 0, nil, func() {}, nil
		}}
		hub, err := transport.NewHub()
		if err != nil {
			t.Fatal(err)
		}
		dispatcher := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: backend}
		connection := &transport.ExperimentalConnection{Dispatcher: dispatcher, Runtime: transport.NewRuntimeQueues(dispatcher)}
		server := httptest.NewServer(&transport.Server{ProtocolVersion: 21, PrimaryToken: "primary-fixture-token", Credentials: resourceTestCredentials{task: task}, Pair: func(context.Context, string) transport.PairDecision { return transport.PairDecision{} }, Handle: connection.Handle})
		defer server.Close()
		client, _, err := websocket.DefaultDialer.Dial("ws"+strings.TrimPrefix(server.URL, "http")+"/v1", nil)
		if err != nil {
			t.Fatal(err)
		}
		defer client.Close()
		if err := client.SetReadDeadline(time.Now().Add(10 * time.Second)); err != nil {
			t.Fatal(err)
		}
		if err := client.WriteJSON(map[string]any{"type": "hello", "protocolVersion": 21, "token": "agent-fixture-token", "clientId": task}); err != nil {
			t.Fatal(err)
		}
		var hello struct{ Type string }
		if err := client.ReadJSON(&hello); err != nil || hello.Type != "hello" {
			t.Fatalf("hello: %s %v", hello.Type, err)
		}
		request := map[string]any{"type": "request", "requestId": id, "sessionId": task, "runtimeId": task, "command": rust.Command}
		if err := client.WriteJSON(request); err != nil {
			t.Fatal(err)
		}
		var reply json.RawMessage
		if err := client.ReadJSON(&reply); err != nil {
			t.Fatal(err)
		}
		// The default status omits optional capabilities. A live response can
		// include host diagnostics. Both should survive typed Rust decoding.
		empty := map[string]any{"type": "response", "requestId": id, "outcome": map[string]any{"status": "ok", "payload": rust.Payload}}
		pairs := [][2]any{{request, empty}, {request, reply}}
		var restored [][2]any
		oracle(t, "exchanges", pairs, &restored)
		raw, err := json.Marshal(pairs)
		if err != nil {
			t.Fatal(err)
		}
		var expected [][2]any
		if err := json.Unmarshal(raw, &expected); err != nil {
			t.Fatal(err)
		}
		if !reflect.DeepEqual(restored, expected) {
			t.Fatal("resource exchange changed during Rust round trip")
		}
		var message struct {
			Outcome struct {
				Status  string
				Payload struct {
					Type   string
					Status resourcebroker.Status
				}
			}
		}
		if err := json.Unmarshal(reply, &message); err != nil {
			t.Fatal(err)
		}
		status := message.Outcome.Payload.Status
		if message.Outcome.Status != "ok" || message.Outcome.Payload.Type != "agentResources" || !status.LeaseStatusSupported || status.Reservations == nil || len(status.Reservations) != 0 {
			t.Fatal("expected empty broker status with lease support")
		}
	})
}
