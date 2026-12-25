package storage

import (
	"context"
	"database/sql"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// Only zero, one, or at least two newlines affect the forwarder. Save each
// owned turn's boundary with its checkpoint so replacement cannot lose it.
// The table name is retained for databases created by earlier Go builds.
const stableHistoricalPendingSchema = `CREATE TABLE IF NOT EXISTS go_stable_historical_reasoning_pending (
 task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL,
 runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL,
 turn_id TEXT NOT NULL, newlines INTEGER NOT NULL CHECK(newlines IN (1,2)),
 PRIMARY KEY(task_id,runtime_instance,runtime_session_id,generation,turn_id)
)`

func loadStableReasoningPending(ctx context.Context, conn *sql.Conn, row StableLink, products map[string]string) (map[string]uint8, error) {
	pending := make(map[string]uint8)
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_historical_reasoning_pending')`).Scan(&exists); err != nil || !exists {
		return pending, err
	}
	rows, err := conn.QueryContext(ctx, `SELECT turn_id,newlines FROM go_stable_historical_reasoning_pending WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=?`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	for rows.Next() {
		var turn string
		var count int
		if err := rows.Scan(&turn, &count); err != nil {
			return nil, err
		}
		id, err := wireuuid.Normalize(turn)
		if err != nil || id != turn || products[turn] == "" || count < 1 || count > 2 {
			return nil, errors.New("invalid historical reasoning boundary")
		}
		pending[turn] = uint8(count)
	}
	return pending, rows.Err()
}

func recordStableReasoningPending(ctx context.Context, conn *sql.Conn, row StableLink, changes map[string]uint8) error {
	if len(changes) == 0 {
		return nil
	}
	if _, err := conn.ExecContext(ctx, stableHistoricalPendingSchema); err != nil {
		return err
	}
	for turn, count := range changes {
		id, err := wireuuid.Normalize(turn)
		if err != nil || id != turn || count > 2 {
			return errors.New("invalid historical reasoning boundary")
		}
		if count == 0 {
			_, err = conn.ExecContext(ctx, `DELETE FROM go_stable_historical_reasoning_pending WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? AND turn_id=?`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, turn)
		} else {
			var qualified bool
			err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_runtime_turn_products WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? AND runtime_turn_id=?)`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, turn).Scan(&qualified)
			if err != nil {
				return err
			}
			if !qualified {
				return errors.New("reasoning boundary lacks turn ownership")
			}
			_, err = conn.ExecContext(ctx, `INSERT INTO go_stable_historical_reasoning_pending(task_id,runtime_instance,runtime_session_id,generation,turn_id,newlines) VALUES(?,?,?,?,?,?) ON CONFLICT(task_id,runtime_instance,runtime_session_id,generation,turn_id) DO UPDATE SET newlines=excluded.newlines`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, turn, count)
		}
		if err != nil {
			return err
		}
	}
	return nil
}
