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

func TestResourceStopRetriesCleanupAndFencesLateStart(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	for _, schema := range []string{stableResourceStopSchema, stableResourceEventSchema, stableResourceTurnSchema} {
		if _, err := conn.ExecContext(ctx, schema); err != nil {
			t.Fatal(err)
		}
	}
	owner := StableLink{SessionID: "20000000-0000-4000-8000-000000000001", RuntimeInstance: "30000000-0000-4000-8000-000000000001", RuntimeSessionID: "40000000-0000-4000-8000-000000000001", Generation: 1}
	turn := "50000000-0000-4000-8000-000000000001"
	if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_resource_turns VALUES(?,?,?,?,'idle','',0,'','','','')`, owner.SessionID, owner.RuntimeInstance, owner.RuntimeSessionID, 1); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_resource_stops VALUES(?,?,?,?,?,0)`, owner.SessionID, owner.RuntimeInstance, owner.RuntimeSessionID, 1, turn); err != nil {
		t.Fatal(err)
	}
	insert := func(seq int, kind, id string) {
		t.Helper()
		if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_resource_events VALUES(?,?,?,?,?,?,?)`, owner.SessionID, owner.RuntimeInstance, owner.RuntimeSessionID, 1, seq, kind, id); err != nil {
			t.Fatal(err)
		}
	}
	insert(1, "turnStarted", turn)
	broker, err := resourcebroker.New(filepath.Join(t.TempDir(), "broker"))
	if err != nil {
		t.Fatal(err)
	}
	status, err := broker.Operate(owner.SessionID, turn, resourcebroker.Operation{Action: "acquire", Resources: resourcebroker.ResourceSet{NativeBuilds: 1}, Purpose: "test", HolderPID: uint32(os.Getpid()), WaitSeconds: 60})
	if err != nil || status.RequestID == nil {
		t.Fatalf("acquire: %+v %v", status, err)
	}
	if _, err := ProcessNextStableResourceLifecycle(ctx, conn, owner, broker.CancelScope); err == nil {
		t.Fatal("processed event before stop cleanup")
	}
	lost := func(task, scope string) error {
		if err := broker.CancelScope(task, scope); err != nil {
			return err
		}
		return errors.New("lost result")
	}
	if _, err := ProcessStableResourceStop(ctx, conn, owner, lost); err == nil {
		t.Fatal("lost cleanup result accepted")
	}
	state, err := LoadStableResourceTurn(ctx, conn, owner)
	if err != nil || !state.StopCleanupPending || state.StopTurnID != turn {
		t.Fatalf("missing stop fence: %+v %v", state, err)
	}
	if processed, err := ProcessStableResourceStop(ctx, conn, owner, broker.CancelScope); err != nil || !processed {
		t.Fatalf("retry: %v", err)
	}
	if processed, err := ProcessNextStableResourceLifecycle(ctx, conn, owner, broker.CancelScope); err != nil || !processed {
		t.Fatalf("late start: %v", err)
	}
	state, err = LoadStableResourceTurn(ctx, conn, owner)
	if err != nil || state.Phase != "interrupted" || state.StopCleanupPending || state.TurnID != turn {
		t.Fatalf("late start reopened stopped turn: %+v %v", state, err)
	}
	insert(2, "turnCancelled", turn)
	if processed, err := ProcessNextStableResourceLifecycle(ctx, conn, owner, broker.CancelScope); err != nil || !processed {
		t.Fatalf("terminal: %v", err)
	}
	state, err = LoadStableResourceTurn(ctx, conn, owner)
	if err != nil || state.Phase != "idle" || state.StopTurnID != "" {
		t.Fatalf("stop not retired: %+v %v", state, err)
	}
	status, err = broker.Operate(owner.SessionID, "", resourcebroker.Operation{Action: "status"})
	if err != nil || len(status.Reservations) != 0 {
		t.Fatalf("reservation survived cleanup: %+v %v", status, err)
	}
	next := "50000000-0000-4000-8000-000000000002"
	insert(3, "turnStarted", next)
	if processed, err := ProcessNextStableResourceLifecycle(ctx, conn, owner, broker.CancelScope); err != nil || !processed {
		t.Fatalf("next turn: %v", err)
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_resource_stops VALUES(?,?,?,?,?,0)`, owner.SessionID, owner.RuntimeInstance, owner.RuntimeSessionID, 1, next); err != nil {
		t.Fatal(err)
	}
	if processed, err := ProcessStableResourceStop(ctx, conn, owner, broker.CancelScope); err != nil || !processed {
		t.Fatalf("stop open turn: %v", err)
	}
	state, err = LoadStableResourceTurn(ctx, conn, owner)
	if err != nil || state.Phase != "interrupted" || state.TurnID != next {
		t.Fatalf("open stopped turn not fenced: %+v %v", state, err)
	}
	insert(4, "turnCompleted", next)
	if processed, err := ProcessNextStableResourceLifecycle(ctx, conn, owner, broker.CancelScope); err != nil || !processed {
		t.Fatalf("completed stopped turn: %v", err)
	}
}

func TestManagedResourceLifecycleRecoversStopBeforeServing(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: "20000000-0000-4000-8000-000000000001", Namespace: "test", RuntimeInstance: "30000000-0000-4000-8000-000000000001", RuntimeSessionID: "40000000-0000-4000-8000-000000000001", Generation: 1, Status: "live"}
	if err := SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	if err := WatchStableResourceLifecycle(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	turn := "50000000-0000-4000-8000-000000000001"
	if _, err := conn.ExecContext(ctx, stableResourceStopSchema); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_resource_stops VALUES(?,?,?,?,?,0)`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, 1, turn); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_resource_events VALUES(?,?,?,?,1,'turnStarted',?)`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, 1, turn); err != nil {
		t.Fatal(err)
	}
	broker, err := resourcebroker.New(filepath.Join(t.TempDir(), "broker"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err = broker.Operate(row.SessionID, turn, resourcebroker.Operation{Action: "acquire", Resources: resourcebroker.ResourceSet{NativeBuilds: 1}, Purpose: "test", HolderPID: uint32(os.Getpid()), WaitSeconds: 60}); err != nil {
		t.Fatal(err)
	}
	live := NewLiveSessions(db)
	manager := NewStableRuntimeManager(live, nil)
	managed := &ManagedStableAttachment{manager: manager, taskID: row.SessionID, attachment: &StableAttachment{row: row, live: live}}
	manager.attachments[row.SessionID] = managed
	if err = managed.EnableResourceLifecycle(ctx, func(task, scope string) error {
		if err := broker.CancelScope(task, scope); err != nil {
			return err
		}
		return errors.New("lost cleanup result")
	}); err == nil {
		t.Fatal("uncertain cleanup enabled lifecycle")
	}
	state, err := LoadStableResourceTurn(ctx, conn, row)
	if err != nil || !state.StopCleanupPending {
		t.Fatalf("failed cleanup lost its fence: %+v %v", state, err)
	}
	if err = managed.EnableResourceLifecycle(ctx, broker.CancelScope); err != nil {
		t.Fatal(err)
	}
	state, err = LoadStableResourceTurn(ctx, conn, row)
	if err != nil || state.Phase != "interrupted" || state.TurnID != turn || state.StopCleanupPending {
		t.Fatalf("stop recovery not complete: %+v %v", state, err)
	}
	status, err := broker.Operate(row.SessionID, "", resourcebroker.Operation{Action: "status"})
	if err != nil || len(status.Reservations) != 0 {
		t.Fatalf("reservation survived recovery: %+v %v", status, err)
	}
}
