package storage

import (
	"context"
	"database/sql"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

const stableResourceCandidateSchema = `CREATE TABLE IF NOT EXISTS go_stable_resource_candidates (
 task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL,
 generation INTEGER NOT NULL, reservation_id TEXT NOT NULL UNIQUE, turn_id TEXT NOT NULL,
 PRIMARY KEY(task_id,runtime_instance,runtime_session_id,generation,reservation_id))`

// PrepareStableResourceCandidate persists a daemon-generated acquisition ID
// before contacting the broker, and returns the currently committed scope.
// The caller must hold the runtime's resource gate through the operation and
// have reconciled pre-watch history and host inventory. An unknown broker
// result must never be retried as a new acquisition with this ID.
func PrepareStableResourceCandidate(ctx context.Context, conn *sql.Conn, owner StableLink, id string) (string, error) {
	row, err := owner.normalized()
	if err != nil {
		return "", err
	}
	id, err = wireuuid.Normalize(id)
	if err != nil || id == "00000000-0000-0000-0000-000000000000" {
		return "", errors.New("invalid resource acquisition identity")
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return "", err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	stored, err := LoadStableLink(ctx, conn, row.SessionID)
	if err != nil {
		return "", err
	}
	if stored == nil || *stored != row || row.Status != "live" {
		return "", ErrSessionWriteConflict
	}
	var watched, pending bool
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_resource_watches WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=?)`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation).Scan(&watched); err != nil {
		return "", err
	}
	if !watched {
		return "", errors.New("resource lifecycle is not watched")
	}
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_resource_events WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=?)`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation).Scan(&pending); err != nil {
		return "", err
	}
	if pending {
		return "", errors.New("resource lifecycle requires reconciliation")
	}
	state, err := LoadStableResourceTurn(ctx, conn, row)
	if err != nil {
		return "", err
	}
	if state.Pending.Sequence != 0 || state.StopTurnID != "" || state.StopCleanupPending {
		return "", errors.New("resource lifecycle requires reconciliation")
	}
	scope := ""
	switch state.Phase {
	case "idle":
	case "open":
		scope = state.TurnID
	default:
		return "", errors.New("resource turn is not available")
	}
	if _, err = conn.ExecContext(ctx, stableResourceCandidateSchema); err != nil {
		return "", err
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_resource_candidates VALUES(?,?,?,?,?,?)`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, id, scope); err != nil {
		return "", err
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		return "", err
	}
	return scope, nil
}

// cleanupStableResourceCandidates keeps each candidate until exact-ID broker
// cleanup is confirmed. Unscoped candidates follow the next terminal turn;
// scoped candidates are limited to that turn, or all at runtime termination.
func cleanupStableResourceCandidates(ctx context.Context, conn *sql.Conn, row StableLink, scope string, all bool, cancel func(string, string) error) error {
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_resource_candidates')`).Scan(&exists); err != nil || !exists {
		return err
	}
	rows, err := conn.QueryContext(ctx, `SELECT reservation_id FROM go_stable_resource_candidates WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? AND (? OR turn_id='' OR turn_id=?) ORDER BY reservation_id`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, all, scope)
	if err != nil {
		return err
	}
	var ids []string
	for rows.Next() {
		var id string
		if err = rows.Scan(&id); err != nil {
			_ = rows.Close()
			return err
		}
		normalized, e := wireuuid.Normalize(id)
		if e != nil || normalized != id {
			_ = rows.Close()
			return errors.New("invalid resource acquisition evidence")
		}
		ids = append(ids, id)
	}
	if err = rows.Err(); err != nil {
		_ = rows.Close()
		return err
	}
	if err = rows.Close(); err != nil {
		return err
	}
	if len(ids) > 0 && cancel == nil {
		return errors.New("prepared resource cleanup is unavailable")
	}
	for _, id := range ids {
		if err = ctx.Err(); err != nil {
			return err
		}
		if err = cancel(row.SessionID, id); err != nil {
			return err
		}
		result, e := conn.ExecContext(ctx, `DELETE FROM go_stable_resource_candidates WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? AND reservation_id=?`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, id)
		if e != nil {
			return e
		}
		count, e := result.RowsAffected()
		if e != nil {
			return e
		}
		if count != 1 {
			return ErrSessionWriteConflict
		}
	}
	return nil
}
