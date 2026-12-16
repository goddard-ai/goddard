package storage

import (
	"context"
	"database/sql"
	"errors"
	"math"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

const stableResourceTurnSchema = `CREATE TABLE IF NOT EXISTS go_stable_resource_turns (
 task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL,
 phase TEXT NOT NULL, turn_id TEXT NOT NULL, pending_seq INTEGER NOT NULL, pending_kind TEXT NOT NULL,
 pending_turn TEXT NOT NULL, target_phase TEXT NOT NULL, cleanup_scope TEXT NOT NULL,
 PRIMARY KEY(task_id,runtime_instance,runtime_session_id,generation))`

// StableResourceTurnState is tied to one runtime generation. A nonzero pending
// sequence or StopCleanupPending fences resource commands. Once stop cleanup
// succeeds, StopTurnID still fences that turn until its terminal host event.
type StableResourceTurnState struct {
	Phase              string
	TurnID             string
	Pending            StableResourceLifecycleEvent
	TargetPhase        string
	CleanupScope       string
	StopTurnID         string
	StopCleanupPending bool
}

func resourceTurnValid(state StableResourceTurnState) bool {
	if state.Phase != "idle" && state.Phase != "open" && state.Phase != "closing" && state.Phase != "stopping" && state.Phase != "interrupted" && state.Phase != "terminated" {
		return false
	}
	if state.TurnID != "" {
		id, err := wireuuid.Normalize(state.TurnID)
		if err != nil || id != state.TurnID {
			return false
		}
	}
	if (state.Phase == "idle" || state.Phase == "terminated") && state.TurnID != "" {
		return false
	}
	if (state.Phase == "open" || state.Phase == "stopping" || state.Phase == "interrupted") && state.TurnID == "" {
		return false
	}
	if state.Pending.Sequence == 0 {
		return state.Pending.Kind == "" && state.Pending.TurnID == "" && state.TargetPhase == "" && state.CleanupScope == "" && state.Phase != "closing"
	}
	if state.Pending.Sequence > math.MaxInt64 || (state.Pending.Kind != "turnStarted" && state.Pending.Kind != "turnCompleted" && state.Pending.Kind != "turnCancelled" && state.Pending.Kind != "terminated") {
		return false
	}
	if state.Pending.Kind == "terminated" {
		if state.Pending.TurnID != "" {
			return false
		}
	} else {
		id, err := wireuuid.Normalize(state.Pending.TurnID)
		if err != nil || id != state.Pending.TurnID {
			return false
		}
	}
	if state.TargetPhase != "idle" && state.TargetPhase != "open" && state.TargetPhase != "stopping" && state.TargetPhase != "interrupted" && state.TargetPhase != "terminated" {
		return false
	}
	if state.CleanupScope != "" {
		id, err := wireuuid.Normalize(state.CleanupScope)
		if err != nil || id != state.CleanupScope || state.Phase != "closing" || state.CleanupScope != state.TurnID {
			return false
		}
	}
	if state.Phase == "closing" {
		switch state.Pending.Kind {
		case "turnCompleted":
			if state.TargetPhase != "idle" || state.TurnID != state.Pending.TurnID {
				return false
			}
		case "turnCancelled":
			// Accept the old target during recovery of a transition written by
			// the earlier experimental consumer.
			if (state.TargetPhase != "idle" && state.TargetPhase != "stopping") || state.TurnID != state.Pending.TurnID {
				return false
			}
		case "terminated":
			if state.TargetPhase != "terminated" {
				return false
			}
		default:
			return false
		}
	} else {
		if state.TargetPhase != state.Phase || state.CleanupScope != "" {
			return false
		}
		if state.Pending.Kind == "turnStarted" {
			if (state.Phase != "open" && state.Phase != "stopping" && state.Phase != "interrupted") || state.TurnID != state.Pending.TurnID {
				return false
			}
		} else if state.Pending.Kind == "terminated" || state.TurnID == state.Pending.TurnID {
			return false
		}
	}
	return true
}

// LoadStableResourceTurn returns durable scope and pending cleanup evidence.
func LoadStableResourceTurn(ctx context.Context, conn *sql.Conn, owner StableLink) (StableResourceTurnState, error) {
	var state StableResourceTurnState
	row, err := owner.normalized()
	if err != nil {
		return state, err
	}
	var seq int64
	err = conn.QueryRowContext(ctx, `SELECT phase,turn_id,pending_seq,pending_kind,pending_turn,target_phase,cleanup_scope FROM go_stable_resource_turns WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=?`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, int64(row.Generation)).Scan(&state.Phase, &state.TurnID, &seq, &state.Pending.Kind, &state.Pending.TurnID, &state.TargetPhase, &state.CleanupScope)
	if err != nil {
		return state, err
	}
	if seq < 0 {
		return state, errors.New("invalid stable resource turn state")
	}
	state.Pending.Sequence = uint64(seq)
	if !resourceTurnValid(state) {
		return state, errors.New("invalid stable resource turn state")
	}
	// Earlier experimental versions incorrectly retained a stopping phase
	// after consuming the host's terminal cancellation. No other path wrote
	// that settled phase, so recover it as idle without inventing an event.
	if state.Phase == "stopping" && state.Pending.Sequence == 0 {
		state.Phase, state.TurnID = "idle", ""
	}
	stop, err := loadStableResourceStop(ctx, conn, row)
	if err != nil {
		return state, err
	}
	if stop != nil {
		state.StopTurnID, state.StopCleanupPending = stop.turn, !stop.cleaned
		if stop.cleaned && state.Pending.Sequence == 0 && state.Phase == "open" && state.TurnID == stop.turn {
			state.Phase = "interrupted"
		}
	}
	return state, nil
}

func writeStableResourceTurn(ctx context.Context, conn *sql.Conn, row StableLink, state StableResourceTurnState) error {
	if !resourceTurnValid(state) {
		return errors.New("invalid stable resource turn transition")
	}
	result, err := conn.ExecContext(ctx, `UPDATE go_stable_resource_turns SET phase=?,turn_id=?,pending_seq=?,pending_kind=?,pending_turn=?,target_phase=?,cleanup_scope=? WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=?`, state.Phase, state.TurnID, int64(state.Pending.Sequence), state.Pending.Kind, state.Pending.TurnID, state.TargetPhase, state.CleanupScope, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, int64(row.Generation))
	if err != nil {
		return err
	}
	count, err := result.RowsAffected()
	if err != nil {
		return err
	}
	if count != 1 {
		return ErrSessionWriteConflict
	}
	return nil
}

// BeginStableResourceLifecycle durably fences the next event. For a terminal
// event, CleanupScope names the exact turn scope whose reservations must be
// cancelled and reconciled before Complete is called. Repeating Begin after a
// crash returns the same pending transition.
func BeginStableResourceLifecycle(ctx context.Context, conn *sql.Conn, owner StableLink, event StableResourceLifecycleEvent) (StableResourceTurnState, error) {
	var empty StableResourceTurnState
	row, err := owner.normalized()
	if err != nil {
		return empty, err
	}
	if event.Sequence == 0 || event.Sequence > math.MaxInt64 {
		return empty, errors.New("invalid resource lifecycle sequence")
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return empty, err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	state, err := LoadStableResourceTurn(ctx, conn, row)
	if err != nil {
		return empty, err
	}
	if state.StopCleanupPending {
		return empty, errors.New("resource stop cleanup is pending")
	}
	var head StableResourceLifecycleEvent
	var seq int64
	err = conn.QueryRowContext(ctx, `SELECT sequence,kind,turn_id FROM go_stable_resource_events WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? ORDER BY sequence LIMIT 1`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, int64(row.Generation)).Scan(&seq, &head.Kind, &head.TurnID)
	if err != nil {
		return empty, err
	}
	if seq <= 0 {
		return empty, errors.New("invalid resource lifecycle evidence")
	}
	head.Sequence = uint64(seq)
	if head != event {
		return empty, ErrSessionWriteConflict
	}
	if state.Pending.Sequence != 0 {
		if state.Pending != event {
			return empty, ErrSessionWriteConflict
		}
		if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
			return empty, err
		}
		return state, nil
	}
	if state.Phase == "terminated" {
		return empty, errors.New("resource runtime is terminated")
	}
	state.Pending = event
	state.TargetPhase = state.Phase
	switch event.Kind {
	case "turnStarted":
		if state.Phase == "idle" {
			if state.StopTurnID != "" && state.StopTurnID != event.TurnID {
				return empty, errors.New("resource stop requires terminal evidence")
			}
			state.Phase = "open"
			if state.StopTurnID == event.TurnID {
				state.Phase = "interrupted"
			}
			state.TurnID = event.TurnID
			state.TargetPhase = state.Phase
		} else if state.TurnID != event.TurnID {
			return empty, errors.New("overlapping resource turns require reconciliation")
		}
	case "turnCompleted", "turnCancelled":
		if state.TurnID == event.TurnID && (state.Phase == "open" || state.Phase == "stopping" || state.Phase == "interrupted") {
			if state.Phase == "open" {
				state.CleanupScope = state.TurnID
			}
			state.Phase = "closing"
			// The stable host's cancellation is a terminal provider event,
			// projected by the Rust daemon as TurnFinished.
			state.TargetPhase = "idle"
		}
	case "terminated":
		if state.Phase == "open" {
			state.CleanupScope = state.TurnID
		}
		state.Phase = "closing"
		state.TargetPhase = "terminated"
	default:
		return empty, errors.New("invalid resource lifecycle event")
	}
	if err = writeStableResourceTurn(ctx, conn, row, state); err != nil {
		return empty, err
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		return empty, err
	}
	return state, nil
}

// CompleteStableResourceLifecycle atomically advances state and acknowledges
// the head event. cleanupConfirmed must reflect completed or reconciled broker
// cancellation for CleanupScope; callers must repeat that effect after a crash.
func CompleteStableResourceLifecycle(ctx context.Context, conn *sql.Conn, owner StableLink, event StableResourceLifecycleEvent, cleanupConfirmed bool) error {
	row, err := owner.normalized()
	if err != nil {
		return err
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	state, err := LoadStableResourceTurn(ctx, conn, row)
	if err != nil {
		return err
	}
	if state.StopCleanupPending {
		return errors.New("resource stop cleanup is pending")
	}
	if state.Pending != event || event.Sequence == 0 {
		return ErrSessionWriteConflict
	}
	if state.CleanupScope != "" && !cleanupConfirmed {
		return errors.New("resource cleanup is not confirmed")
	}
	state.Phase = state.TargetPhase
	if state.Pending.Kind == "turnCancelled" && state.Phase == "stopping" {
		state.Phase = "idle" // Finish a pending transition from older versions.
	}
	if state.Phase == "idle" || state.Phase == "terminated" {
		state.TurnID = ""
	}
	state.Pending = StableResourceLifecycleEvent{}
	state.TargetPhase = ""
	state.CleanupScope = ""
	if err = writeStableResourceTurn(ctx, conn, row, state); err != nil {
		return err
	}
	if err = ackStableResourceLifecycle(ctx, conn, row, event); err != nil {
		return err
	}
	if state.StopTurnID != "" && (event.Kind == "terminated" || ((event.Kind == "turnCancelled" || event.Kind == "turnCompleted") && event.TurnID == state.StopTurnID)) {
		if _, err = conn.ExecContext(ctx, `DELETE FROM go_stable_resource_stops WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? AND turn_id=? AND cleaned=1`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, state.StopTurnID); err != nil {
			return err
		}
	}
	_, err = conn.ExecContext(ctx, "COMMIT")
	return err
}

// ProcessNextStableResourceLifecycle applies at most one ordered event. The
// caller must serialize this with resource commands for the same runtime and
// keep that gate until the event completes. A failed or interrupted cleanup
// leaves the durable fence and event intact for an idempotent retry.
func ProcessNextStableResourceLifecycle(ctx context.Context, conn *sql.Conn, owner StableLink, cancelScope func(task, scope string) error, cancelPrepared ...func(string, string) error) (bool, error) {
	row, err := owner.normalized()
	if err != nil {
		return false, err
	}
	if cancelScope == nil {
		return false, errors.New("resource cleanup is unavailable")
	}
	if len(cancelPrepared) > 1 {
		return false, errors.New("invalid prepared resource cleanup")
	}
	var cancel func(string, string) error
	if len(cancelPrepared) == 1 {
		cancel = cancelPrepared[0]
	}
	var event StableResourceLifecycleEvent
	var seq int64
	err = conn.QueryRowContext(ctx, `SELECT sequence,kind,turn_id FROM go_stable_resource_events WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? ORDER BY sequence LIMIT 1`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, int64(row.Generation)).Scan(&seq, &event.Kind, &event.TurnID)
	if errors.Is(err, sql.ErrNoRows) {
		return false, nil
	}
	if err != nil {
		return false, err
	}
	if seq <= 0 {
		return false, errors.New("invalid resource lifecycle evidence")
	}
	event.Sequence = uint64(seq)
	state, err := BeginStableResourceLifecycle(ctx, conn, row, event)
	if err != nil {
		return false, err
	}
	if state.CleanupScope != "" {
		if err = ctx.Err(); err != nil {
			return false, err
		}
		if err = cancelScope(row.SessionID, state.CleanupScope); err != nil {
			return false, err
		}
	}
	terminal := event.Kind == "turnCompleted" || event.Kind == "turnCancelled"
	if event.Kind == "terminated" || (terminal && (state.Phase == "closing" || state.Phase == "idle")) {
		if err = cleanupStableResourceCandidates(ctx, conn, row, event.TurnID, event.Kind == "terminated", cancel); err != nil {
			return false, err
		}
	}
	if err = CompleteStableResourceLifecycle(ctx, conn, row, event, true); err != nil {
		return false, err
	}
	return true, nil
}
