package storage

import (
	"context"
	"database/sql"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

const stableResourceRemovalSchema = `CREATE TABLE IF NOT EXISTS go_stable_resource_removals (
 task_id TEXT PRIMARY KEY NOT NULL)`

// recordStableResourceRemoval is called inside the task deletion transaction.
// A watch may exist even when there are no candidates yet; retaining the task
// marker allows later recovery to account for an operation already in flight.
func recordStableResourceRemoval(ctx context.Context, conn *sql.Conn, task string) error {
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_resource_watches')`).Scan(&exists); err != nil || !exists {
		return err
	}
	var watched bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_resource_watches WHERE task_id=?)`, task).Scan(&watched); err != nil || !watched {
		return err
	}
	if _, err := conn.ExecContext(ctx, stableResourceRemovalSchema); err != nil {
		return err
	}
	_, err := conn.ExecContext(ctx, `INSERT INTO go_stable_resource_removals(task_id) VALUES(?) ON CONFLICT(task_id) DO NOTHING`, task)
	return err
}

// DrainRemovedResourceCandidates retries exact-ID cleanup for committed task
// removals. The owner must first fence all resource operations and admissions
// for these tasks, including any in-flight broker call. At startup this must
// run before allowing new resource operations. A failed cleanup keeps its
// marker and remaining candidates for retry. This does not stop host sessions
// or remove reservations that were not recorded as Go candidates.
func DrainRemovedResourceCandidates(ctx context.Context, conn *sql.Conn, cancel func(string, string) error) error {
	return drainRemovedResourceCandidates(ctx, conn, cancel, nil)
}

// A non-nil selection is safe only while the caller fences those tasks.
func drainRemovedResourceCandidates(ctx context.Context, conn *sql.Conn, cancel func(string, string) error, selection map[string]bool) error {
	if conn == nil || cancel == nil {
		return errors.New("resource removal cleanup is unavailable")
	}
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_resource_removals')`).Scan(&exists); err != nil || !exists {
		return err
	}
	rows, err := conn.QueryContext(ctx, `SELECT task_id FROM go_stable_resource_removals ORDER BY task_id`)
	if err != nil {
		return err
	}
	var tasks []string
	for rows.Next() {
		var task string
		if err = rows.Scan(&task); err != nil {
			_ = rows.Close()
			return err
		}
		if selection != nil && !selection[task] {
			continue
		}
		id, e := wireuuid.Normalize(task)
		if e != nil || id != task {
			_ = rows.Close()
			return errors.New("invalid resource removal identity")
		}
		tasks = append(tasks, task)
	}
	if err = rows.Err(); err != nil {
		_ = rows.Close()
		return err
	}
	if err = rows.Close(); err != nil {
		return err
	}
	for _, task := range tasks {
		var live bool
		if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?)`, task).Scan(&live); err != nil {
			return err
		}
		if live {
			return errors.New("removed resource task exists again")
		}
		var candidates bool
		if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_resource_candidates')`).Scan(&candidates); err != nil {
			return err
		}
		if candidates {
			owners, e := conn.QueryContext(ctx, `SELECT DISTINCT runtime_instance,runtime_session_id,generation FROM go_stable_resource_candidates WHERE task_id=? ORDER BY runtime_instance,runtime_session_id,generation`, task)
			if e != nil {
				return e
			}
			var links []StableLink
			for owners.Next() {
				link := StableLink{SessionID: task}
				if e = owners.Scan(&link.RuntimeInstance, &link.RuntimeSessionID, &link.Generation); e != nil {
					_ = owners.Close()
					return e
				}
				links = append(links, link)
			}
			if e = owners.Err(); e != nil {
				_ = owners.Close()
				return e
			}
			if e = owners.Close(); e != nil {
				return e
			}
			for _, link := range links {
				if e = cleanupStableResourceCandidates(ctx, conn, link, "", true, cancel); e != nil {
					return e
				}
			}
		}
		if _, err = conn.ExecContext(ctx, `DELETE FROM go_stable_resource_removals WHERE task_id=?`, task); err != nil {
			return err
		}
	}
	return nil
}
