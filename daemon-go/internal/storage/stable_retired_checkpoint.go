package storage

import (
	"context"
	"database/sql"
)

// This additive table is understood by the Rust rollback guard. The watermark
// records only events already committed with the matching live link, never the
// termination event that was observed but not projected into the transcript.
const stableRetiredCheckpointSchema = `CREATE TABLE IF NOT EXISTS go_stable_retired_checkpoints (
 task_id TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL,
 generation INTEGER NOT NULL, applied_seq INTEGER NOT NULL,
 PRIMARY KEY(task_id,runtime_instance,runtime_session_id,generation))`

func retireStableCheckpoint(ctx context.Context, conn *sql.Conn, row StableLink, command string) error {
	if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	if err := ensureSwitchCanRetireIntents(ctx, conn, row.SessionID, &row); err != nil {
		return err
	}
	if _, err := conn.ExecContext(ctx, stableRetiredCheckpointSchema); err != nil {
		return err
	}
	result, err := conn.ExecContext(ctx, `INSERT INTO go_stable_retired_checkpoints(task_id,runtime_instance,runtime_session_id,generation,applied_seq)
 SELECT session_id,runtime_instance,runtime_session_id,generation,applied_seq FROM stable_runtime_links
 WHERE session_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? AND applied_seq=? AND status='live'
 ON CONFLICT(task_id,runtime_instance,runtime_session_id,generation) DO NOTHING`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, int64(row.Generation), int64(row.AppliedSeq))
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
	result, err = conn.ExecContext(ctx, `DELETE FROM stable_runtime_links WHERE session_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? AND applied_seq=? AND status='live'`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, int64(row.Generation), int64(row.AppliedSeq))
	if err != nil {
		return err
	}
	count, err = result.RowsAffected()
	if err != nil {
		return err
	}
	if count != 1 {
		return ErrSessionWriteConflict
	}
	if err = deleteSwitchStop(ctx, conn, row, command); err != nil {
		return err
	}
	if err = clearStoppedHostHoldsAfterRetirement(ctx, conn, row); err != nil {
		return err
	}
	_, err = conn.ExecContext(ctx, "COMMIT")
	return err
}
