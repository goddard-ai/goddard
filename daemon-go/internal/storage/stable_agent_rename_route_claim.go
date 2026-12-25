package storage

import (
	"context"
	"database/sql"
	"errors"
	"strconv"
)

// captureRenameRouteClaims records that the old route was clean at the exact
// controller transition. It runs inside the same transaction as the route
// epoch claim; the evidence alone does not authorize reopening a card.
func captureRenameRouteClaims(ctx context.Context, conn *sql.Conn, namespace, instance string, epoch uint64) error {
	if epoch < 2 {
		return nil
	}
	var tables int
	if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('go_stable_rename_cards','go_stable_ask_admissions','go_stable_ask_hosts','go_stable_ask_owners')`).Scan(&tables); err != nil {
		return err
	}
	if tables != 4 {
		return nil
	}
	if _, err := conn.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_rename_route_claims (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, namespace TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, prior_runtime_id TEXT NOT NULL, prior_epoch TEXT NOT NULL, claimed_epoch TEXT NOT NULL)`); err != nil {
		return err
	}
	var before int64
	if err := conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&before); err != nil {
		return err
	}
	result, err := conn.ExecContext(ctx, `INSERT INTO go_stable_rename_route_claims SELECT a.request_id,a.task_id,h.namespace,h.runtime_instance,a.runtime_session_id,a.generation,d.daemon_runtime_id,o.epoch,? FROM go_stable_ask_admissions a
JOIN go_stable_ask_hosts h ON h.request_id=a.request_id
JOIN go_stable_ask_owners o ON o.request_id=a.request_id
JOIN go_stable_rename_cards c ON c.request_id=a.request_id AND c.task_id=a.task_id AND c.runtime_instance=h.runtime_instance AND c.runtime_session_id=a.runtime_session_id AND c.generation=a.generation
JOIN stable_runtime_receipts r ON r.request_id=a.request_id AND r.session_id=a.task_id AND r.generation=a.generation AND r.class=a.class
JOIN stable_runtime_links l ON l.session_id=a.task_id AND l.namespace=h.namespace AND l.runtime_instance=h.runtime_instance AND l.runtime_session_id=a.runtime_session_id AND l.generation=a.generation AND l.status='live'
JOIN go_stable_daemon_routes d ON d.task_id=a.task_id AND d.namespace=h.namespace AND d.runtime_instance=h.runtime_instance AND d.host_session_id=a.runtime_session_id AND d.generation=a.generation
WHERE h.namespace=? AND h.runtime_instance=? AND o.epoch=? AND d.controller_epoch=o.epoch AND d.state='active' AND d.write_fence_version=5 AND d.checkpoint_pending=0 AND a.subject_json!='null' AND c.payload_json!='null' AND r.outcome=? ON CONFLICT(request_id) DO NOTHING`, strconv.FormatUint(epoch, 10), namespace, instance, strconv.FormatUint(epoch-1, 10), string(stableIngressPending))
	if err != nil {
		return err
	}
	count, err := result.RowsAffected()
	if err != nil {
		return err
	}
	var after int64
	if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil {
		return err
	}
	if after-before != count {
		return errors.New("rename route claim had unexpected side effects")
	}
	return nil
}
