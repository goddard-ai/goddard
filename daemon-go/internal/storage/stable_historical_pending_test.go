package storage

import (
	"context"
	"path/filepath"
	"testing"
)

func TestHistoricalReasoningBoundaryOwnershipAndDeletion(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: "10000000-0000-4000-8000-000000000001", Namespace: "host", RuntimeSessionID: "10000000-0000-4000-8000-000000000002", RuntimeInstance: "10000000-0000-4000-8000-000000000003", Generation: 1, Status: "live"}
	const turn = "10000000-0000-4000-8000-000000000004"
	const product = "10000000-0000-4000-8000-000000000005"
	other := row
	other.SessionID = "10000000-0000-4000-8000-000000000006"
	for _, owner := range []StableLink{row, other} {
		if err := recordStableRuntimeTurnProducts(ctx, conn, owner, map[string]string{turn: product}); err != nil {
			t.Fatal(err)
		}
	}
	if err := recordStableReasoningPending(ctx, conn, row, map[string]uint8{"10000000-0000-4000-8000-000000000007": 1}); err == nil {
		t.Fatal("unassociated turn boundary accepted")
	}
	if err := recordStableReasoningPending(ctx, conn, row, map[string]uint8{turn: 3}); err == nil {
		t.Fatal("invalid boundary count accepted")
	}
	if err := recordStableReasoningPending(ctx, conn, row, map[string]uint8{turn: 2}); err != nil {
		t.Fatal(err)
	}
	if err := recordStableReasoningPending(ctx, conn, other, map[string]uint8{turn: 1}); err != nil {
		t.Fatal(err)
	}
	if _, err := loadStableReasoningPending(ctx, conn, row, nil); err == nil {
		t.Fatal("unbound boundary accepted")
	}
	pending, err := loadStableReasoningPending(ctx, conn, row, map[string]string{turn: product})
	if err != nil || pending[turn] != 2 {
		t.Fatalf("qualified boundary: %+v %v", pending, err)
	}
	if _, err := conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	if err := deleteStoredSessionRows(ctx, conn, row.SessionID); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `COMMIT`); err != nil {
		t.Fatal(err)
	}
	var remaining int
	if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_historical_reasoning_pending WHERE task_id=?`, row.SessionID).Scan(&remaining); err != nil || remaining != 0 {
		t.Fatalf("deleted task boundary: %d %v", remaining, err)
	}
	pending, err = loadStableReasoningPending(ctx, conn, other, map[string]string{turn: product})
	if err != nil || pending[turn] != 1 {
		t.Fatalf("other task boundary changed: %+v %v", pending, err)
	}
}
