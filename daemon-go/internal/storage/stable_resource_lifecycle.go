package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// StableResourceLifecycleEvent is committed source evidence, distinct from
// user-facing projections which can merge or suppress terminal events.
type StableResourceLifecycleEvent struct {
	Sequence uint64
	Kind     string
	TurnID   string // Empty only for termination.
}

const stableResourceWatchSchema = `CREATE TABLE IF NOT EXISTS go_stable_resource_watches (
 task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL,
 generation INTEGER NOT NULL, start_seq INTEGER NOT NULL,
 PRIMARY KEY(task_id,runtime_instance,runtime_session_id,generation))`
const stableResourceEventSchema = `CREATE TABLE IF NOT EXISTS go_stable_resource_events (
 task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL,
 generation INTEGER NOT NULL, sequence INTEGER NOT NULL, kind TEXT NOT NULL, turn_id TEXT NOT NULL,
 PRIMARY KEY(task_id,runtime_instance,runtime_session_id,generation,sequence))`

func hasStableResourceWatch(ctx context.Context, conn *sql.Conn, row StableLink) (bool, error) {
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_resource_watches')`).Scan(&exists); err != nil || !exists {
		return false, err
	}
	var watched bool
	err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_resource_watches WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=?)`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation).Scan(&watched)
	return watched, err
}

// WatchStableResourceLifecycle opts a specific live runtime generation into
// durable source events. The caller must reconcile earlier history/inventory
// before enabling resource commands; this watch covers only later checkpoints.
func WatchStableResourceLifecycle(ctx context.Context, conn *sql.Conn, expected StableLink) error {
	row, err := expected.normalized()
	if err != nil {
		return err
	}
	if row.Status != "live" || row.Generation > math.MaxInt64 || row.AppliedSeq > math.MaxInt64 {
		return errors.New("invalid resource lifecycle owner")
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	stored, err := LoadStableLink(ctx, conn, row.SessionID)
	if err != nil {
		return err
	}
	if stored == nil || *stored != row {
		return ErrSessionWriteConflict
	}
	if _, err = conn.ExecContext(ctx, stableResourceWatchSchema); err != nil {
		return err
	}
	if _, err = conn.ExecContext(ctx, stableResourceEventSchema); err != nil {
		return err
	}
	if _, err = conn.ExecContext(ctx, stableResourceTurnSchema); err != nil {
		return err
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_resource_watches(task_id,runtime_instance,runtime_session_id,generation,start_seq) VALUES(?,?,?,?,?) ON CONFLICT(task_id,runtime_instance,runtime_session_id,generation) DO NOTHING`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, int64(row.Generation), int64(row.AppliedSeq)); err != nil {
		return err
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_resource_turns(task_id,runtime_instance,runtime_session_id,generation,phase,turn_id,pending_seq,pending_kind,pending_turn,target_phase,cleanup_scope) VALUES(?,?,?,?,'idle','',0,'','','','') ON CONFLICT(task_id,runtime_instance,runtime_session_id,generation) DO NOTHING`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, int64(row.Generation)); err != nil {
		return err
	}
	_, err = conn.ExecContext(ctx, "COMMIT")
	return err
}

func stableResourceLifecycle(events []json.RawMessage) ([]StableResourceLifecycleEvent, error) {
	var result []StableResourceLifecycleEvent
	for _, raw := range events {
		outer, err := strictFields(raw, "sequence", "event")
		if err != nil {
			return nil, err
		}
		body, err := strictFields(outer["event"], "kind", "turnId")
		if err != nil {
			return nil, err
		}
		kind := jsonString(body["kind"])
		if kind != "turnStarted" && kind != "turnCompleted" && kind != "turnCancelled" && kind != "terminated" {
			continue
		}
		var seq *uint64
		if json.Unmarshal(outer["sequence"], &seq) != nil || seq == nil || *seq > math.MaxInt64 {
			return nil, errors.New("invalid resource lifecycle sequence")
		}
		turn := ""
		if kind != "terminated" {
			turn, err = wireuuid.Normalize(jsonString(body["turnId"]))
			if err != nil {
				return nil, errors.New("invalid resource lifecycle turn")
			}
		}
		result = append(result, StableResourceLifecycleEvent{Sequence: *seq, Kind: kind, TurnID: turn})
	}
	return result, nil
}

// appendStableResourceLifecycle runs inside the checkpoint transaction.
func appendStableResourceLifecycle(ctx context.Context, conn *sql.Conn, row StableLink, supplied bool, events []StableResourceLifecycleEvent) error {
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_resource_watches')`).Scan(&exists); err != nil || !exists {
		return err
	}
	var watched bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_resource_watches WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=?)`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, int64(row.Generation)).Scan(&watched); err != nil || !watched {
		return err
	}
	if !supplied {
		return errors.New("watched resource lifecycle requires source events")
	}
	for _, event := range events {
		if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_resource_events(task_id,runtime_instance,runtime_session_id,generation,sequence,kind,turn_id) VALUES(?,?,?,?,?,?,?)`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, int64(row.Generation), int64(event.Sequence), event.Kind, event.TurnID); err != nil {
			return err
		}
	}
	return nil
}

// LoadStableResourceLifecycle returns unacknowledged events in host order.
func LoadStableResourceLifecycle(ctx context.Context, conn *sql.Conn, owner StableLink) ([]StableResourceLifecycleEvent, error) {
	row, err := owner.normalized()
	if err != nil {
		return nil, err
	}
	var exists bool
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_resource_events')`).Scan(&exists); err != nil || !exists {
		return nil, err
	}
	rows, err := conn.QueryContext(ctx, `SELECT sequence,kind,turn_id FROM go_stable_resource_events WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? ORDER BY sequence`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, int64(row.Generation))
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var result []StableResourceLifecycleEvent
	for rows.Next() {
		var seq int64
		var event StableResourceLifecycleEvent
		if err = rows.Scan(&seq, &event.Kind, &event.TurnID); err != nil {
			return nil, err
		}
		if seq < 1 || (event.Kind != "turnStarted" && event.Kind != "turnCompleted" && event.Kind != "turnCancelled" && event.Kind != "terminated") {
			return nil, errors.New("invalid resource lifecycle evidence")
		}
		if event.Kind == "terminated" {
			if event.TurnID != "" {
				return nil, errors.New("invalid resource lifecycle evidence")
			}
		} else {
			id, e := wireuuid.Normalize(event.TurnID)
			if e != nil || id != event.TurnID {
				return nil, errors.New("invalid resource lifecycle evidence")
			}
		}
		event.Sequence = uint64(seq)
		result = append(result, event)
	}
	return result, rows.Err()
}

// ackStableResourceLifecycle removes exactly the oldest matching event. It is
// called only in the same transaction that completes the resource transition.
func ackStableResourceLifecycle(ctx context.Context, conn *sql.Conn, owner StableLink, event StableResourceLifecycleEvent) error {
	row, err := owner.normalized()
	if err != nil {
		return err
	}
	if event.Sequence == 0 || event.Sequence > math.MaxInt64 {
		return errors.New("invalid resource lifecycle sequence")
	}
	result, err := conn.ExecContext(ctx, `DELETE FROM go_stable_resource_events WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? AND sequence=? AND kind=? AND turn_id=? AND sequence=(SELECT MIN(sequence) FROM go_stable_resource_events WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=?)`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, int64(row.Generation), int64(event.Sequence), event.Kind, event.TurnID, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, int64(row.Generation))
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
