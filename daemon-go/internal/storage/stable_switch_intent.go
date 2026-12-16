package storage

import (
	"context"
	"database/sql"
	"errors"
)

// The original stop command is durable before host contact. A missing host
// receipt never permits another command identity or a replacement provider.
const stableSwitchStopSchema = `CREATE TABLE IF NOT EXISTS go_stable_switch_stops (
 task_id TEXT PRIMARY KEY, command_id TEXT NOT NULL UNIQUE,
 runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL)`

func ensureNoPendingSwitchStop(ctx context.Context, conn *sql.Conn, task string) error {
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_switch_stops')`).Scan(&exists); err != nil || !exists {
		return err
	}
	var pending bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_switch_stops WHERE task_id=?)`, task).Scan(&pending); err != nil {
		return err
	}
	if pending {
		return errors.New("provider stop requires reconciliation")
	}
	return nil
}

func switchStopCommandExists(ctx context.Context, conn *sql.Conn, first, second string) (bool, error) {
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_switch_stops')`).Scan(&exists); err != nil || !exists {
		return false, err
	}
	var collision bool
	err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_switch_stops WHERE command_id IN (?,?))`, first, second).Scan(&collision)
	return collision, err
}

func insertSwitchStop(ctx context.Context, conn *sql.Conn, row StableLink, command string) error {
	if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	if _, err := conn.ExecContext(ctx, stableSwitchStopSchema); err != nil {
		return err
	}
	if err := ensureNoPendingSwitchStop(ctx, conn, row.SessionID); err != nil {
		return err
	}
	if collision, err := configCommandExists(ctx, conn, command, command); err != nil {
		return err
	} else if collision {
		return errors.New("runtime command identity was already used")
	}
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_submission_intents')`).Scan(&exists); err != nil {
		return err
	}
	if exists {
		var collision bool
		if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_submission_intents WHERE submit_command_id=? OR permit_command_id=?)`, command, command).Scan(&collision); err != nil {
			return err
		}
		if collision {
			return errors.New("runtime command identity was already used")
		}
	}
	result, err := conn.ExecContext(ctx, `INSERT INTO go_stable_switch_stops(task_id,command_id,runtime_instance,runtime_session_id,generation)
 SELECT session_id,?,runtime_instance,runtime_session_id,generation FROM stable_runtime_links
 WHERE session_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? AND applied_seq=? AND status='live'`, command, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, int64(row.Generation), int64(row.AppliedSeq))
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
	_, err = conn.ExecContext(ctx, "COMMIT")
	return err
}

func deleteSwitchStop(ctx context.Context, conn *sql.Conn, row StableLink, command string) error {
	result, err := conn.ExecContext(ctx, `DELETE FROM go_stable_switch_stops WHERE task_id=? AND command_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=?`, row.SessionID, command, row.RuntimeInstance, row.RuntimeSessionID, int64(row.Generation))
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
