package storage

import (
	"context"
	"database/sql"
	"errors"
	"reflect"
)

type bossRouteWriteRow struct {
	task, namespace, instance, session, runtime, state string
	generation                                         int64
	epoch                                              sql.NullString
	fence                                              sql.NullInt64
	pending                                            int64
}

type bossWriteAccountingKey struct{}

// Only certified snapshot writes contribute to the transaction's accounting.
// The surrounding admission compares this against SQLite's total changes.
type bossWriteAccounting struct {
	writes  int64
	effects int64
}

func bossRouteWriteRows(ctx context.Context, conn *sql.Conn) ([]bossRouteWriteRow, error) {
	rows, err := conn.QueryContext(ctx, `SELECT task_id,namespace,runtime_instance,host_session_id,generation,daemon_runtime_id,state,controller_epoch,write_fence_version,checkpoint_pending FROM go_stable_daemon_routes ORDER BY task_id`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var result []bossRouteWriteRow
	for rows.Next() {
		var row bossRouteWriteRow
		if err := rows.Scan(&row.task, &row.namespace, &row.instance, &row.session, &row.generation, &row.runtime, &row.state, &row.epoch, &row.fence, &row.pending); err != nil {
			return nil, err
		}
		result = append(result, row)
	}
	return result, rows.Err()
}

// CertifyBossSnapshotWrite executes one trusted Boss row write while allowing
// only the installed global route invalidation fences to change other rows.
// The caller owns an immediate transaction and must roll it back on error.
// Invalidated routes remain invalid; this does not certify or reactivate them.
func CertifyBossSnapshotWrite(ctx context.Context, conn *sql.Conn, query string, args ...any) error {
	var hasRoutes bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_daemon_routes')`).Scan(&hasRoutes); err != nil {
		return err
	}
	var expected []bossRouteWriteRow
	var invalidations int64
	if hasRoutes {
		present, err := daemonRouteFencesPresent(ctx, conn)
		if err != nil {
			return err
		}
		if !present {
			return errors.New("Boss snapshot route fences are unavailable")
		}
		expected, err = bossRouteWriteRows(ctx, conn)
		if err != nil {
			return err
		}
		for i := range expected {
			switch expected[i].state {
			case "active", "dirty", "preparing":
				expected[i].state = "invalid"
				invalidations++
			}
		}
	}
	var before, after int64
	if err := conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&before); err != nil {
		return err
	}
	result, err := conn.ExecContext(ctx, query, args...)
	if err != nil {
		return err
	}
	affected, err := result.RowsAffected()
	if err != nil {
		return err
	}
	if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil {
		return err
	}
	if affected != 1 || after-before != 1+invalidations {
		return errors.New("unexpected Boss snapshot write effects")
	}
	if hasRoutes {
		actual, err := bossRouteWriteRows(ctx, conn)
		if err != nil {
			return err
		}
		if !reflect.DeepEqual(actual, expected) {
			return errors.New("unexpected Boss snapshot route effects")
		}
	}
	if accounting, ok := ctx.Value(bossWriteAccountingKey{}).(*bossWriteAccounting); ok {
		accounting.writes++
		accounting.effects += after - before
	}
	return nil
}
