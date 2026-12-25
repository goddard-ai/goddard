package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"
	"strconv"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// A read receipt is bracketed by a durable pending route and an owner-bound
// marker. No route may be restored from a preexisting dirty or pending state.
const readIngressFenceSchema = `CREATE TABLE IF NOT EXISTS go_stable_read_ingress_fences (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, namespace TEXT NOT NULL, runtime_instance TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, epoch TEXT NOT NULL, daemon_runtime_id TEXT NOT NULL DEFAULT '')`

// Older experimental markers lack a runtime identity and remain ineligible
// for takeover. Adding the column preserves them without inventing evidence.
func ensureReadIngressFenceSchema(ctx context.Context, conn *sql.Conn) error {
	if _, err := conn.ExecContext(ctx, readIngressFenceSchema); err != nil {
		return err
	}
	var columns int
	if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM pragma_table_info('go_stable_read_ingress_fences') WHERE name='daemon_runtime_id'`).Scan(&columns); err != nil {
		return err
	}
	if columns == 0 {
		_, err := conn.ExecContext(ctx, `ALTER TABLE go_stable_read_ingress_fences ADD COLUMN daemon_runtime_id TEXT NOT NULL DEFAULT ''`)
		return err
	}
	return nil
}

type readIngressOwner struct {
	namespace, instance string
	epoch               uint64
}

func reserveReadIngress(ctx context.Context, db *sql.DB, task string, session runtimeipc.SessionRef, request runtimeipc.ForwardedRequest, now uint64, owner readIngressOwner) (bool, bool, json.RawMessage) {
	uncertain := func() json.RawMessage {
		return ingressOutcome("uncertain", "execution acceptance could not be persisted")
	}
	if db == nil || session.Generation > math.MaxInt64 || now > math.MaxInt64 || owner.epoch == 0 || owner.namespace == "" || request.Class != "cli" || request.Session != session {
		return false, false, uncertain()
	}
	id, e := wireuuid.Normalize(task)
	if e != nil || id != task {
		return false, false, uncertain()
	}
	rid, e := wireuuid.Normalize(request.RequestID)
	if e != nil || rid != request.RequestID {
		return false, false, uncertain()
	}
	if outcome, found, err := readStableIngressReceipt(ctx, db, task, session, request, now); err != nil {
		return false, false, uncertain()
	} else if found {
		return false, false, outcome
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		return false, false, uncertain()
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return false, false, uncertain()
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	row, err := LoadStableLink(ctx, conn, task)
	if err != nil {
		return false, false, uncertain()
	}
	clean := false
	if row != nil && row.Status == "live" && row.Namespace == owner.namespace && row.RuntimeInstance == owner.instance && row.RuntimeSessionID == session.SessionID && row.Generation == session.Generation {
		clean, err = daemonRouteCleanAtWriteStart(ctx, conn, *row, owner.epoch, false)
		if err != nil {
			return false, false, uncertain()
		}
	}
	var beforeChanges int64
	if clean {
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&beforeChanges); err != nil {
			return false, false, uncertain()
		}
	}
	result, err := conn.ExecContext(ctx, `INSERT INTO stable_runtime_receipts (request_id,session_id,generation,class,outcome,recorded_at) VALUES (?,?,?,?,?,?) ON CONFLICT(request_id) DO NOTHING`, rid, task, int64(session.Generation), request.Class, string(stableIngressPending), int64(now))
	if err != nil {
		return false, false, uncertain()
	}
	n, err := result.RowsAffected()
	if err != nil {
		return false, false, uncertain()
	}
	if n != 1 {
		_, _ = conn.ExecContext(ctx, "ROLLBACK")
		out, found, e := readStableIngressReceipt(ctx, db, task, session, request, now)
		if e != nil || !found {
			return false, false, uncertain()
		}
		return false, false, out
	}
	if clean {
		var afterChanges int64
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&afterChanges); err != nil {
			return false, false, uncertain()
		}
		// One receipt and its fence update are the only qualified writes.
		// Additional trigger effects must not be recertified.
		if afterChanges-beforeChanges != 2 {
			clean = false
			if _, err = conn.ExecContext(ctx, `UPDATE go_stable_daemon_routes SET state='dirty' WHERE task_id=? AND state='active'`, task); err != nil {
				return false, false, uncertain()
			}
		}
	}
	if clean {
		if err = ensureReadIngressFenceSchema(ctx, conn); err != nil {
			return false, false, uncertain()
		}
		var markerBefore int64
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&markerBefore); err != nil {
			return false, false, uncertain()
		}
		if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_read_ingress_fences (request_id,task_id,namespace,runtime_instance,runtime_session_id,generation,epoch,daemon_runtime_id) SELECT ?,?,?,?,?,?,?,daemon_runtime_id FROM go_stable_daemon_routes WHERE task_id=? AND state='dirty'`, rid, task, owner.namespace, owner.instance, session.SessionID, int64(session.Generation), strconv.FormatUint(owner.epoch, 10), task); err != nil {
			return false, false, uncertain()
		}
		if err = finishDaemonRouteWrite(ctx, conn, *row, owner.epoch, true); err != nil {
			return false, false, uncertain()
		}
		var markerAfter int64
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&markerAfter); err != nil || markerAfter-markerBefore != 2 {
			return false, false, uncertain()
		}
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		return false, false, uncertain()
	}
	return true, clean, nil
}

func completeReadIngress(ctx context.Context, db *sql.DB, task string, session runtimeipc.SessionRef, request runtimeipc.ForwardedRequest, owner readIngressOwner, outcome json.RawMessage) error {
	if !validIngressOutcome(outcome) {
		return errors.New("invalid read ingress outcome")
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	var markerRuntime string
	err = conn.QueryRowContext(ctx, `SELECT daemon_runtime_id FROM go_stable_read_ingress_fences WHERE request_id=? AND task_id=? AND namespace=? AND runtime_instance=? AND runtime_session_id=? AND generation=? AND epoch=?`, request.RequestID, task, owner.namespace, owner.instance, session.SessionID, int64(session.Generation), strconv.FormatUint(owner.epoch, 10)).Scan(&markerRuntime)
	if err != nil {
		return errors.New("read ingress route marker changed")
	}
	row, err := LoadStableLink(ctx, conn, task)
	if err != nil {
		return err
	}
	clean := false
	var currentRuntime string
	runtimeErr := conn.QueryRowContext(ctx, `SELECT daemon_runtime_id FROM go_stable_daemon_routes WHERE task_id=?`, task).Scan(&currentRuntime)
	validRuntime, runtimeIDErr := wireuuid.Normalize(markerRuntime)
	if runtimeErr == nil && runtimeIDErr == nil && validRuntime == markerRuntime && markerRuntime != "00000000-0000-0000-0000-000000000000" && currentRuntime == markerRuntime && row != nil && row.Status == "live" && row.Namespace == owner.namespace && row.RuntimeInstance == owner.instance && row.RuntimeSessionID == session.SessionID && row.Generation == session.Generation {
		clean, err = daemonRouteCleanAtWriteStart(ctx, conn, *row, owner.epoch, true)
		if err != nil {
			return err
		}
	}
	var beforeChanges int64
	if clean {
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&beforeChanges); err != nil {
			return err
		}
	}
	result, err := conn.ExecContext(ctx, `UPDATE stable_runtime_receipts SET outcome=? WHERE request_id=? AND session_id=? AND generation=? AND class=? AND outcome=?`, string(outcome), request.RequestID, task, int64(session.Generation), request.Class, string(stableIngressPending))
	if err != nil {
		return err
	}
	n, err := result.RowsAffected()
	if err != nil || n != 1 {
		return errors.New("read ingress receipt changed")
	}
	if clean {
		var afterChanges int64
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&afterChanges); err != nil {
			return err
		}
		if afterChanges-beforeChanges != 2 {
			clean = false
			if _, err = conn.ExecContext(ctx, `UPDATE go_stable_daemon_routes SET state='dirty' WHERE task_id=? AND state='active'`, task); err != nil {
				return err
			}
		}
	}
	var markerBefore int64
	if clean {
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&markerBefore); err != nil {
			return err
		}
		if err = finishDaemonRouteWrite(ctx, conn, *row, owner.epoch, false); err != nil {
			return err
		}
	}
	if _, err = conn.ExecContext(ctx, `DELETE FROM go_stable_read_ingress_fences WHERE request_id=?`, request.RequestID); err != nil {
		return err
	}
	if clean {
		var markerAfter int64
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&markerAfter); err != nil {
			return err
		}
		if markerAfter-markerBefore != 2 {
			return errors.New("read ingress route had unexpected trigger effects")
		}
	}
	_, err = conn.ExecContext(ctx, "COMMIT")
	return err
}

// recoverAbandonedReadRoutes runs inside the epoch-claim transaction after
// the caller has acquired the immediate successor host controller. The old
// read is never repeated: its uncertain receipt remains the durable outcome.
func recoverAbandonedReadRoutes(ctx context.Context, conn *sql.Conn, namespace, instance string, epoch uint64) (int64, error) {
	if epoch < 2 {
		return 0, nil
	}
	var columns int
	if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM pragma_table_info('go_stable_read_ingress_fences') WHERE name='daemon_runtime_id'`).Scan(&columns); err != nil {
		return 0, err
	}
	if columns != 1 {
		return 0, nil
	}
	oldEpoch, newEpoch := strconv.FormatUint(epoch-1, 10), strconv.FormatUint(epoch, 10)
	rows, err := conn.QueryContext(ctx, `SELECT m.request_id,m.task_id,m.daemon_runtime_id FROM go_stable_read_ingress_fences m
 JOIN go_stable_daemon_routes d ON d.task_id=m.task_id AND d.namespace=m.namespace AND d.runtime_instance=m.runtime_instance AND d.host_session_id=m.runtime_session_id AND d.generation=m.generation AND d.controller_epoch=m.epoch AND d.daemon_runtime_id=m.daemon_runtime_id
 JOIN stable_runtime_links l ON l.session_id=m.task_id AND l.namespace=m.namespace AND l.runtime_instance=m.runtime_instance AND l.runtime_session_id=m.runtime_session_id AND l.generation=m.generation AND l.status='live'
 JOIN stable_runtime_receipts r ON r.request_id=m.request_id AND r.session_id=m.task_id AND r.generation=m.generation AND r.class='cli' AND r.outcome=?
 WHERE m.namespace=? AND m.runtime_instance=? AND m.epoch=? AND d.state='active' AND d.write_fence_version=5 AND d.checkpoint_pending=1
 AND NOT EXISTS(SELECT 1 FROM go_stable_read_ingress_fences other WHERE other.task_id=m.task_id AND other.request_id!=m.request_id)`, string(stableIngressPending), namespace, instance, oldEpoch)
	if err != nil {
		return 0, err
	}
	type candidate struct{ request, task, runtime string }
	var candidates []candidate
	for rows.Next() {
		var c candidate
		if err = rows.Scan(&c.request, &c.task, &c.runtime); err != nil {
			rows.Close()
			return 0, err
		}
		valid := true
		for _, id := range []string{c.request, c.task, c.runtime} {
			normalized, e := wireuuid.Normalize(id)
			if e != nil || normalized != id || id == "00000000-0000-0000-0000-000000000000" {
				valid = false
				break
			}
		}
		if valid {
			candidates = append(candidates, c)
		}
	}
	if err = rows.Err(); err != nil {
		rows.Close()
		return 0, err
	}
	if err = rows.Close(); err != nil {
		return 0, err
	}
	var count int64
	for _, c := range candidates {
		var before int64
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&before); err != nil {
			return 0, err
		}
		result, err := conn.ExecContext(ctx, `UPDATE go_stable_daemon_routes SET controller_epoch=?,checkpoint_pending=0 WHERE task_id=? AND daemon_runtime_id=? AND namespace=? AND runtime_instance=? AND controller_epoch=? AND state='active' AND write_fence_version=5 AND checkpoint_pending=1`, newEpoch, c.task, c.runtime, namespace, instance, oldEpoch)
		if err != nil {
			return 0, err
		}
		n, err := result.RowsAffected()
		if err != nil || n != 1 {
			return 0, errors.New("abandoned read route changed")
		}
		result, err = conn.ExecContext(ctx, `DELETE FROM go_stable_read_ingress_fences WHERE request_id=? AND task_id=? AND namespace=? AND runtime_instance=? AND epoch=? AND daemon_runtime_id=?`, c.request, c.task, namespace, instance, oldEpoch, c.runtime)
		if err != nil {
			return 0, err
		}
		n, err = result.RowsAffected()
		if err != nil || n != 1 {
			return 0, errors.New("abandoned read marker changed")
		}
		var after int64
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil {
			return 0, err
		}
		if after-before != 2 {
			return 0, errors.New("abandoned read route had unexpected trigger effects")
		}
		count++
	}
	return count, nil
}
