//go:build darwin || linux

package backend

import (
	"context"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestResourceIngressScopesAndDeduplicatesReservations(t *testing.T) {
	const task = "10000000-0000-4000-8000-000000000001"
	const runtime = "10000000-0000-4000-8000-000000000002"
	const turn = "10000000-0000-4000-8000-000000000003"
	ctx := context.Background()
	db := seedHydrationDB(t, t.TempDir(), true, false, false, false)
	defer db.Close()
	broker, err := resourcebroker.New(filepath.Join(t.TempDir(), "broker"))
	if err != nil {
		t.Fatal(err)
	}
	owner, err := resourcebroker.NewTurnOwner(task, broker)
	if err != nil {
		t.Fatal(err)
	}
	if err = owner.StartScope(turn); err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	hub.BeginRuntime(task, runtime)
	sub, err := hub.Subscribe(transport.Admission{}, task)
	if err != nil {
		t.Fatal(err)
	}
	defer hub.Unsubscribe(sub)
	b := &ResourcesBackend{Hub: hub, IsBoss: func(string) bool { return false }, Resolve: func(_ context.Context, gotTask, gotRuntime string) (*resourcebroker.TurnOwner, uint32, func(), error) {
		if gotTask != task || gotRuntime != runtime {
			return nil, 0, nil, fmt.Errorf("wrong owner")
		}
		return owner, 0, func() {}, nil
	}}
	session := runtimeipc.SessionRef{SessionID: runtime, Generation: 1}
	req := runtimeipc.ForwardedRequest{RequestID: "10000000-0000-4000-8000-000000000004", Session: session, Class: "cli", Subject: json.RawMessage(fmt.Sprintf(`{"type":"agentResources","operation":{"action":"acquire","resources":{"native_builds":1},"purpose":"test","holder_pid":%d,"wait_seconds":60}}`, os.Getpid()))}
	calls := 0
	execute := func(ctx context.Context, req runtimeipc.ForwardedRequest) json.RawMessage {
		calls++
		return transport.ExecuteAgentIngress(ctx, b, task, runtime, req.RequestID, req.Subject)
	}
	first := storage.ServeStableIngress(ctx, db, task, session, req, 1, execute)
	second := storage.ServeStableIngress(ctx, db, task, session, req, 2, execute)
	var result struct {
		Outcome string `json:"outcome"`
		Result  struct {
			Status resourcebroker.Status `json:"status"`
		} `json:"result"`
	}
	if err = json.Unmarshal(first, &result); err != nil || result.Outcome != "completed" || string(first) != string(second) || calls != 1 || result.Result.Status.RequestID == nil || len(result.Result.Status.Reservations) != 1 {
		t.Fatalf("ingress response: %s, calls=%d, err=%v", first, calls, err)
	}
	row := result.Result.Status.Reservations[0]
	if row.Task != task || row.TurnID == nil || *row.TurnID != turn {
		t.Fatalf("wrong reservation owner: %+v", row)
	}
	select {
	case event := <-sub.Messages:
		if event.Event.Kind != "activity" || !strings.Contains(string(event.Event.Payload), "Resources: test") {
			t.Fatalf("wrong activity: %+v", event)
		}
	default:
		t.Fatal("missing resource activity")
	}
	if err = <-owner.Settle(true); err != nil {
		t.Fatal(err)
	}
	status, err := broker.Operate(task, "", resourcebroker.Operation{Action: "status"})
	if err != nil || len(status.Reservations) != 0 {
		t.Fatalf("reservation survived turn cleanup: %+v %v", status, err)
	}
}

func TestResourceBackendRejectsUnauthorizedRequests(t *testing.T) {
	const task = "10000000-0000-4000-8000-000000000001"
	b := &ResourcesBackend{IsBoss: func(string) bool { return true }, Resolve: func(context.Context, string, string) (*resourcebroker.TurnOwner, uint32, func(), error) {
		t.Fatal("unauthorized request reached broker")
		return nil, 0, nil, nil
	}}
	acquire := transport.Request{Command: json.RawMessage(`{"type":"agentResources","operation":{"action":"acquire","resources":{},"purpose":"x","holder_pid":1}}`)}
	if _, err := b.Handle(context.Background(), acquire, ""); err == nil {
		t.Fatal("unscoped request accepted")
	}
	if _, err := b.Handle(context.Background(), acquire, task); err == nil {
		t.Fatal("Boss acquire accepted")
	}
	for _, op := range []string{`{"action":"reanchor","id":"` + task + `","owner_pid":1}`, `{"action":"admission","id":"` + task + `","resources":{},"purpose":"x","claim":{"daemon":"` + task + `","provider":"p","model":"m","live_limit":1,"hard_cap":1}}`} {
		req := transport.Request{Command: json.RawMessage(`{"type":"agentResources","operation":` + op + `}`)}
		if _, err := b.Handle(context.Background(), req, task); err == nil {
			t.Fatalf("daemon-only operation accepted: %s", op)
		}
	}
	broker, err := resourcebroker.New(filepath.Join(t.TempDir(), "broker"))
	if err != nil {
		t.Fatal(err)
	}
	other, err := resourcebroker.NewTurnOwner("10000000-0000-4000-8000-000000000002", broker)
	if err != nil {
		t.Fatal(err)
	}
	released := false
	b.IsBoss = func(string) bool { return false }
	b.Resolve = func(context.Context, string, string) (*resourcebroker.TurnOwner, uint32, func(), error) {
		return other, 0, func() { released = true }, nil
	}
	if _, err := b.Handle(context.Background(), acquire, task); err == nil || !released {
		t.Fatal("mismatched authority was accepted or its gate was not released")
	}
}

func TestResourceBackendReanchorsUnscopedLease(t *testing.T) {
	const task = "10000000-0000-4000-8000-000000000001"
	broker, err := resourcebroker.New(filepath.Join(t.TempDir(), "broker"))
	if err != nil {
		t.Fatal(err)
	}
	owner, err := resourcebroker.NewTurnOwner(task, broker)
	if err != nil {
		t.Fatal(err)
	}
	b := &ResourcesBackend{IsBoss: func(string) bool { return false }, Resolve: func(context.Context, string, string) (*resourcebroker.TurnOwner, uint32, func(), error) {
		return owner, uint32(os.Getpid()), func() {}, nil
	}}
	req := transport.Request{Command: json.RawMessage(fmt.Sprintf(`{"type":"agentResources","operation":{"action":"acquire","resources":{"native_builds":1},"purpose":"test","holder_pid":%d}}`, os.Getpid()))}
	if _, err := b.Handle(context.Background(), req, task); err != nil {
		t.Fatal(err)
	}
	status, err := broker.Operate(task, "", resourcebroker.Operation{Action: "status"})
	if err != nil || len(status.Reservations) != 1 || status.Reservations[0].OwnerPID == nil || *status.Reservations[0].OwnerPID != uint32(os.Getpid()) {
		t.Fatalf("unscoped reservation not anchored: %+v %v", status, err)
	}
	if err = <-owner.Revoke(); err != nil {
		t.Fatal(err)
	}
}
