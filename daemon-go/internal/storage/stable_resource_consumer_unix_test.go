//go:build darwin || linux

package storage

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
)

func TestResourceLifecycleConsumerRetriesCommittedCleanup(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	for _, schema := range []string{stableResourceWatchSchema, stableResourceEventSchema, stableResourceTurnSchema} {
		if _, err := conn.ExecContext(ctx, schema); err != nil {
			t.Fatal(err)
		}
	}
	owner := StableLink{SessionID: "20000000-0000-4000-8000-000000000001", RuntimeInstance: "30000000-0000-4000-8000-000000000001", RuntimeSessionID: "40000000-0000-4000-8000-000000000001", Generation: 1}
	if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_resource_turns VALUES(?,?,?,?,'idle','',0,'','','','')`, owner.SessionID, owner.RuntimeInstance, owner.RuntimeSessionID, 1); err != nil {
		t.Fatal(err)
	}
	insert := func(event StableResourceLifecycleEvent) {
		t.Helper()
		if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_resource_events VALUES(?,?,?,?,?,?,?)`, owner.SessionID, owner.RuntimeInstance, owner.RuntimeSessionID, 1, int64(event.Sequence), event.Kind, event.TurnID); err != nil {
			t.Fatal(err)
		}
	}
	broker, err := resourcebroker.New(filepath.Join(t.TempDir(), "broker"))
	if err != nil {
		t.Fatal(err)
	}
	turn := "50000000-0000-4000-8000-000000000001"
	insert(StableResourceLifecycleEvent{Sequence: 1, Kind: "turnStarted", TurnID: turn})
	processed, err := ProcessNextStableResourceLifecycle(ctx, conn, owner, broker.CancelScope)
	if err != nil || !processed {
		t.Fatalf("start: %v", err)
	}
	status, err := broker.Operate(owner.SessionID, turn, resourcebroker.Operation{Action: "acquire", Resources: resourcebroker.ResourceSet{NativeBuilds: 1}, Purpose: "test", HolderPID: uint32(os.Getpid()), WaitSeconds: 60})
	if err != nil || status.RequestID == nil || len(status.Reservations) != 1 || status.Reservations[0].GrantedAt == nil {
		t.Fatalf("acquisition: %+v %v", status, err)
	}
	insert(StableResourceLifecycleEvent{Sequence: 2, Kind: "turnCancelled", TurnID: turn})
	lost := func(task, scope string) error {
		if err := broker.CancelScope(task, scope); err != nil {
			return err
		}
		return errors.New("lost cleanup result")
	}
	if processed, err = ProcessNextStableResourceLifecycle(ctx, conn, owner, lost); err == nil || processed {
		t.Fatal("uncertain cleanup acknowledged")
	}
	state, err := LoadStableResourceTurn(ctx, conn, owner)
	if err != nil || state.Phase != "closing" || state.CleanupScope != turn {
		t.Fatalf("cleanup fence lost: %+v %v", state, err)
	}
	processed, err = ProcessNextStableResourceLifecycle(ctx, conn, owner, broker.CancelScope)
	if err != nil || !processed {
		t.Fatalf("cleanup retry: %v", err)
	}
	state, err = LoadStableResourceTurn(ctx, conn, owner)
	if err != nil || state.Phase != "idle" || state.TurnID != "" || state.Pending.Sequence != 0 {
		t.Fatalf("cleanup did not settle: %+v %v", state, err)
	}
	next := "50000000-0000-4000-8000-000000000002"
	insert(StableResourceLifecycleEvent{Sequence: 3, Kind: "turnStarted", TurnID: next})
	if processed, err = ProcessNextStableResourceLifecycle(ctx, conn, owner, broker.CancelScope); err != nil || !processed {
		t.Fatalf("next turn could not start: %v", err)
	}
	status, err = broker.Operate(owner.SessionID, next, resourcebroker.Operation{Action: "acquire", Resources: resourcebroker.ResourceSet{NativeBuilds: 1}, Purpose: "next", HolderPID: uint32(os.Getpid()), WaitSeconds: 60})
	if err != nil || status.RequestID == nil || len(status.Reservations) != 1 || status.Reservations[0].GrantedAt == nil {
		t.Fatalf("cleanup did not free capacity: %+v %v", status, err)
	}
}
