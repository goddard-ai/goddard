package storage

import (
	"context"
	"path/filepath"
	"testing"
)

func TestStableACPStateOwnershipRollbackAndDeletion(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: "10000000-0000-4000-8000-000000000001", Namespace: "host", RuntimeSessionID: "10000000-0000-4000-8000-000000000002", RuntimeInstance: "10000000-0000-4000-8000-000000000003", Generation: 1, Status: "live"}
	other := row
	other.SessionID = "10000000-0000-4000-8000-000000000004"
	state := cloneStableACPState(nil)
	state.Tools["child"] = stableACPToolState{Kind: "command", Title: "Echo"}
	state.Calls["agent"] = map[string]bool{"child": true}
	state.Finished["earlier"] = false
	if err := recordStableACPState(ctx, conn, row, state); err != nil {
		t.Fatal(err)
	}
	if err := recordStableACPState(ctx, conn, other, state); err != nil {
		t.Fatal(err)
	}
	copyState, err := loadStableACPState(ctx, conn, row)
	if err != nil || copyState == nil || !copyState.Calls["agent"]["child"] || copyState.Finished["earlier"] {
		t.Fatalf("stored state: %+v %v", copyState, err)
	}
	foreign := row
	foreign.Generation++
	if got, err := loadStableACPState(ctx, conn, foreign); err != nil || got != nil {
		t.Fatalf("foreign generation inherited state: %+v %v", got, err)
	}
	detached := cloneStableACPState(copyState)
	delete(detached.Calls["agent"], "child")
	delete(detached.Tools, "child")
	if !copyState.Calls["agent"]["child"] || copyState.Tools["child"].Kind != "command" {
		t.Fatal("detached parser mutated committed state")
	}
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	if err = recordStableACPState(ctx, conn, row, detached); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `ROLLBACK`); err != nil {
		t.Fatal(err)
	}
	restored, err := loadStableACPState(ctx, conn, row)
	if err != nil || !restored.Calls["agent"]["child"] {
		t.Fatalf("rollback changed state: %+v %v", restored, err)
	}
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	if err = deleteStoredSessionRows(ctx, conn, row.SessionID); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `COMMIT`); err != nil {
		t.Fatal(err)
	}
	if got, err := loadStableACPState(ctx, conn, row); err != nil || got != nil {
		t.Fatalf("deleted task state: %+v %v", got, err)
	}
	if got, err := loadStableACPState(ctx, conn, other); err != nil || got == nil || !got.Calls["agent"]["child"] {
		t.Fatalf("other task state changed: %+v %v", got, err)
	}
}
