package storage

import (
	"context"
	"database/sql"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

const stableResourceStopSchema = `CREATE TABLE IF NOT EXISTS go_stable_resource_stops (
 task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL,
 generation INTEGER NOT NULL, turn_id TEXT NOT NULL, cleaned INTEGER NOT NULL,
 PRIMARY KEY(task_id,runtime_instance,runtime_session_id,generation))`

// recordStableResourceStop runs inside the user-stop transaction. A watch is
// opt-in, so existing runtimes without resource ownership remain unaffected.
func recordStableResourceStop(ctx context.Context, conn *sql.Conn, owner StableLink, turn string) error {
	if turn == "" {
		return nil
	}
	var err error
	turn, err = wireuuid.Normalize(turn)
	if err != nil {
		return err
	}
	var exists bool
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_resource_watches')`).Scan(&exists); err != nil || !exists {
		return err
	}
	row, err := owner.normalized()
	if err != nil {
		return err
	}
	stored, err := LoadStableLink(ctx, conn, row.SessionID)
	if err != nil {
		return err
	}
	if stored == nil || *stored != row {
		return ErrSessionWriteConflict
	}
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_resource_watches WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=?)`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation).Scan(&exists); err != nil || !exists {
		return err
	}
	if _, err = conn.ExecContext(ctx, stableResourceStopSchema); err != nil {
		return err
	}
	result, err := conn.ExecContext(ctx, `INSERT INTO go_stable_resource_stops VALUES(?,?,?,?,?,0) ON CONFLICT(task_id,runtime_instance,runtime_session_id,generation) DO UPDATE SET turn_id=turn_id WHERE turn_id=excluded.turn_id`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, turn)
	if err != nil {
		return err
	}
	count, err := result.RowsAffected()
	if err != nil {
		return err
	}
	if count != 1 {
		return errors.New("another resource stop requires reconciliation")
	}
	return nil
}

type stableResourceStop struct {
	turn    string
	cleaned bool
}

func loadStableResourceStop(ctx context.Context, conn *sql.Conn, owner StableLink) (*stableResourceStop, error) {
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_resource_stops')`).Scan(&exists); err != nil || !exists {
		return nil, err
	}
	var stop stableResourceStop
	var cleaned int
	err := conn.QueryRowContext(ctx, `SELECT turn_id,cleaned FROM go_stable_resource_stops WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=?`, owner.SessionID, owner.RuntimeInstance, owner.RuntimeSessionID, owner.Generation).Scan(&stop.turn, &cleaned)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	id, err := wireuuid.Normalize(stop.turn)
	if err != nil || id != stop.turn || (cleaned != 0 && cleaned != 1) {
		return nil, errors.New("invalid resource stop evidence")
	}
	stop.cleaned = cleaned == 1
	return &stop, nil
}

// ProcessStableResourceStop retries the exact turn cleanup until its result is
// durably recorded. The caller must hold the runtime's resource authority gate
// across this call, lifecycle processing, and resource operations.
func ProcessStableResourceStop(ctx context.Context, conn *sql.Conn, owner StableLink, cancelScope func(string, string) error, cancelPrepared ...func(string, string) error) (bool, error) {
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
	stop, err := loadStableResourceStop(ctx, conn, row)
	if err != nil || stop == nil || stop.cleaned {
		return false, err
	}
	if err = ctx.Err(); err != nil {
		return false, err
	}
	if err = cancelScope(row.SessionID, stop.turn); err != nil {
		return false, err
	}
	if err = cleanupStableResourceCandidates(ctx, conn, row, stop.turn, false, cancel); err != nil {
		return false, err
	}
	result, err := conn.ExecContext(ctx, `UPDATE go_stable_resource_stops SET cleaned=1 WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? AND turn_id=? AND cleaned=0`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, stop.turn)
	if err != nil {
		return false, err
	}
	count, err := result.RowsAffected()
	if err != nil {
		return false, err
	}
	if count != 1 {
		return false, ErrSessionWriteConflict
	}
	return true, nil
}
