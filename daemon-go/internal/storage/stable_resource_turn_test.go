package storage

import (
	"context"
	"path/filepath"
	"testing"
)

func TestResourceTurnTransitionsFenceCleanupAndStaleEvents(t *testing.T) {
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
	begin := func(event StableResourceLifecycleEvent) StableResourceTurnState {
		t.Helper()
		state, err := BeginStableResourceLifecycle(ctx, conn, owner, event)
		if err != nil {
			t.Fatal(err)
		}
		return state
	}
	finish := func(event StableResourceLifecycleEvent, confirmed bool) {
		t.Helper()
		if err := CompleteStableResourceLifecycle(ctx, conn, owner, event, confirmed); err != nil {
			t.Fatal(err)
		}
	}
	turn := "50000000-0000-4000-8000-000000000001"
	stale := "50000000-0000-4000-8000-000000000002"
	start := StableResourceLifecycleEvent{Sequence: 1, Kind: "turnStarted", TurnID: turn}
	insert(start)
	state := begin(start)
	if state.Phase != "open" || state.TurnID != turn || state.Pending != start {
		t.Fatalf("start: %+v", state)
	}
	finish(start, false)
	old := StableResourceLifecycleEvent{Sequence: 2, Kind: "turnCompleted", TurnID: stale}
	insert(old)
	state = begin(old)
	if state.CleanupScope != "" || state.TargetPhase != "open" {
		t.Fatalf("stale terminal affected owner: %+v", state)
	}
	finish(old, false)
	cancel := StableResourceLifecycleEvent{Sequence: 3, Kind: "turnCancelled", TurnID: turn}
	insert(cancel)
	state = begin(cancel)
	if state.Phase != "closing" || state.CleanupScope != turn {
		t.Fatalf("missing cancellation fence: %+v", state)
	}
	if err := CompleteStableResourceLifecycle(ctx, conn, owner, cancel, false); err == nil {
		t.Fatal("unconfirmed cleanup completed")
	}
	if _, err := conn.ExecContext(ctx, `CREATE TRIGGER fail_resource_ack BEFORE DELETE ON go_stable_resource_events BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if err := CompleteStableResourceLifecycle(ctx, conn, owner, cancel, true); err == nil {
		t.Fatal("injected acknowledgement failure succeeded")
	}
	reloaded, err := LoadStableResourceTurn(ctx, conn, owner)
	if err != nil || reloaded != state {
		t.Fatalf("failed acknowledgement lost fence: %+v %v", reloaded, err)
	}
	if _, err = conn.ExecContext(ctx, "DROP TRIGGER fail_resource_ack"); err != nil {
		t.Fatal(err)
	}
	finish(cancel, true)
	state, err = LoadStableResourceTurn(ctx, conn, owner)
	if err != nil || state.Phase != "idle" || state.TurnID != "" {
		t.Fatalf("cancelled turn did not finish: %+v %v", state, err)
	}
	startedAgain := StableResourceLifecycleEvent{Sequence: 4, Kind: "turnStarted", TurnID: stale}
	insert(startedAgain)
	state = begin(startedAgain)
	if state.TargetPhase != "open" || state.TurnID != stale {
		t.Fatal("next turn did not open")
	}
	finish(startedAgain, false)
	complete := StableResourceLifecycleEvent{Sequence: 5, Kind: "turnCompleted", TurnID: turn}
	insert(complete)
	state = begin(complete)
	if state.CleanupScope != "" || state.TargetPhase != "open" || state.TurnID != stale {
		t.Fatalf("old completion affected next turn: %+v", state)
	}
	finish(complete, false)
	if _, err = conn.ExecContext(ctx, `UPDATE go_stable_resource_turns SET phase='closing',pending_seq=6,pending_kind='turnCancelled',pending_turn=?,target_phase='open',turn_id=?`, turn, turn); err != nil {
		t.Fatal(err)
	}
	if _, err = LoadStableResourceTurn(ctx, conn, owner); err == nil {
		t.Fatal("corrupt pending transition was accepted")
	}
}

func TestResourceTurnRecoversLegacyCancelledState(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	for _, schema := range []string{stableResourceEventSchema, stableResourceTurnSchema} {
		if _, err := conn.ExecContext(ctx, schema); err != nil {
			t.Fatal(err)
		}
	}
	owner := StableLink{SessionID: "20000000-0000-4000-8000-000000000001", RuntimeInstance: "30000000-0000-4000-8000-000000000001", RuntimeSessionID: "40000000-0000-4000-8000-000000000001", Generation: 1}
	turn := "50000000-0000-4000-8000-000000000001"
	if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_resource_turns VALUES(?,?,?,?,'closing',?,1,'turnCancelled',?,'stopping',?)`, owner.SessionID, owner.RuntimeInstance, owner.RuntimeSessionID, 1, turn, turn, turn); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_resource_events VALUES(?,?,?,?,1,'turnCancelled',?)`, owner.SessionID, owner.RuntimeInstance, owner.RuntimeSessionID, 1, turn); err != nil {
		t.Fatal(err)
	}
	event := StableResourceLifecycleEvent{Sequence: 1, Kind: "turnCancelled", TurnID: turn}
	if err := CompleteStableResourceLifecycle(ctx, conn, owner, event, true); err != nil {
		t.Fatal(err)
	}
	state, err := LoadStableResourceTurn(ctx, conn, owner)
	if err != nil || state.Phase != "idle" || state.TurnID != "" {
		t.Fatalf("pending legacy cancellation: %+v %v", state, err)
	}
	if _, err = conn.ExecContext(ctx, `UPDATE go_stable_resource_turns SET phase='stopping',turn_id=?`, turn); err != nil {
		t.Fatal(err)
	}
	state, err = LoadStableResourceTurn(ctx, conn, owner)
	if err != nil || state.Phase != "idle" || state.TurnID != "" {
		t.Fatalf("settled legacy cancellation: %+v %v", state, err)
	}
}
