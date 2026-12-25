package storage

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"strconv"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

const daemonRouteSchema = `CREATE TABLE IF NOT EXISTS go_stable_daemon_routes (task_id TEXT PRIMARY KEY, namespace TEXT NOT NULL, runtime_instance TEXT NOT NULL, host_session_id TEXT NOT NULL, generation INTEGER NOT NULL, daemon_runtime_id TEXT NOT NULL, state TEXT NOT NULL, controller_epoch TEXT, write_fence_version INTEGER, checkpoint_pending INTEGER NOT NULL DEFAULT 0)`

// PrepareDaemonRoute records an unexposed desktop runtime identity. Callers
// must hold the exclusive daemon data-directory lock for the entire lifetime
// of the managed owner. A crash before activation leaves the route fenced.
func (a *ManagedStableAttachment) PrepareDaemonRoute(ctx context.Context, runtime string) error {
	return a.writeDaemonRoute(ctx, runtime, false)
}

// ActivateDaemonRoute makes a prepared identity eligible for later recovery.
// It must be called only after replay and ingress supervision are installed,
// while the backend route is still locked against commands and attachment.
func (a *ManagedStableAttachment) ActivateDaemonRoute(ctx context.Context, runtime string) error {
	return a.writeDaemonRoute(ctx, runtime, true)
}

func (a *ManagedStableAttachment) writeDaemonRoute(ctx context.Context, runtime string, activate bool) error {
	id, err := wireuuid.Normalize(runtime)
	if err != nil || id != runtime || id == "00000000-0000-0000-0000-000000000000" {
		return errors.New("invalid daemon runtime identity")
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.manager == nil || a.attachment == nil {
		return errors.New("stable runtime attachment is closed")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return errors.New("stable runtime attachment was replaced")
	}
	attachment := a.attachment
	attachment.mu.Lock()
	defer attachment.mu.Unlock()
	if attachment.stopped || attachment.live == nil || attachment.live.db == nil {
		return errors.New("stable runtime attachment is stopped")
	}
	owner, ok := a.owner.(*runtimeipc.SharedController)
	if !ok || owner == nil {
		return errors.New("stable runtime controller is unavailable")
	}
	namespace, instance := owner.Identity()
	row := attachment.row
	if row.Namespace != namespace || row.RuntimeInstance != instance || row.Status != "live" {
		return errors.New("stable runtime attachment owner changed")
	}
	attachment.live.writeMu.Lock()
	defer attachment.live.writeMu.Unlock()
	conn, err := attachment.live.db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	return writeStableDaemonRoute(ctx, conn, row, runtime, owner.Grant().Epoch, activate)
}

func writeStableDaemonRoute(ctx context.Context, conn *sql.Conn, row StableLink, runtime string, epoch uint64, activate bool) error {
	if epoch == 0 {
		return errors.New("invalid daemon route controller epoch")
	}
	normal, err := row.normalized()
	if err != nil || normal != row {
		return errors.New("invalid stable runtime link")
	}
	id, err := wireuuid.Normalize(runtime)
	if err != nil || id != runtime || id == "00000000-0000-0000-0000-000000000000" {
		return errors.New("invalid daemon runtime identity")
	}
	if _, err := conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), `ROLLBACK`)
	current, err := LoadStableLink(ctx, conn, row.SessionID)
	if err != nil {
		return err
	}
	if current == nil || *current != row || current.Status != "live" {
		return errors.New("stable runtime link changed")
	}
	if err = ensureDaemonRouteSchema(ctx, conn); err != nil {
		return err
	}
	var result sql.Result
	if activate {
		result, err = conn.ExecContext(ctx, `UPDATE go_stable_daemon_routes SET state='active' WHERE task_id=? AND namespace=? AND runtime_instance=? AND host_session_id=? AND generation=? AND daemon_runtime_id=? AND controller_epoch=? AND write_fence_version=5 AND checkpoint_pending=0 AND state='preparing'`, row.SessionID, row.Namespace, row.RuntimeInstance, row.RuntimeSessionID, int64(row.Generation), runtime, strconv.FormatUint(epoch, 10))
	} else {
		result, err = conn.ExecContext(ctx, `INSERT INTO go_stable_daemon_routes(task_id,namespace,runtime_instance,host_session_id,generation,daemon_runtime_id,state,controller_epoch,write_fence_version) VALUES(?,?,?,?,?,?,'preparing',?,5) ON CONFLICT(task_id) DO UPDATE SET namespace=excluded.namespace,runtime_instance=excluded.runtime_instance,host_session_id=excluded.host_session_id,generation=excluded.generation,daemon_runtime_id=excluded.daemon_runtime_id,state='preparing',controller_epoch=excluded.controller_epoch,write_fence_version=5,checkpoint_pending=0`, row.SessionID, row.Namespace, row.RuntimeInstance, row.RuntimeSessionID, int64(row.Generation), runtime, strconv.FormatUint(epoch, 10))
	}
	if err != nil {
		return err
	}
	count, err := result.RowsAffected()
	if err != nil || count != 1 {
		return errors.New("daemon runtime route changed")
	}
	_, err = conn.ExecContext(ctx, `COMMIT`)
	return err
}

type daemonRouteFence struct{ name, sql string }

func daemonRouteFences() []daemonRouteFence {
	var fences []daemonRouteFence
	for _, table := range []struct{ name, key string }{
		{"sessions", "id"}, {"session_details", "session_id"}, {"messages", "session_id"},
		{"transcript_heads", "session_id"}, {"transcript_entries", "session_id"},
		{"transcript_payloads", "session_id"}, {"transcript_turns", "session_id"},
		{"stable_runtime_links", "session_id"}, {"stable_runtime_receipts", "session_id"},
		{"wireframe_discussions", "task_id"},
	} {
		for _, operation := range []string{"INSERT", "UPDATE", "DELETE"} {
			name := "go_route_fence_" + table.name + "_" + strings.ToLower(operation)
			var predicate string
			switch operation {
			case "INSERT":
				predicate = "task_id=NEW." + table.key
			case "DELETE":
				predicate = "task_id=OLD." + table.key
			default:
				predicate = "task_id=OLD." + table.key + " OR task_id=NEW." + table.key
			}
			sql := fmt.Sprintf("CREATE TRIGGER %s AFTER %s ON %s BEGIN UPDATE go_stable_daemon_routes SET state='dirty' WHERE state='active' AND (%s); END", name, operation, table.name, predicate)
			fences = append(fences, daemonRouteFence{name, sql})
		}
	}
	// Project paths and ownership affect how a session is resumed. A writer
	// that changes its project must invalidate every associated route, even
	// when it never touches the session row itself.
	for _, operation := range []string{"INSERT", "UPDATE", "DELETE"} {
		name := "go_route_fence_projects_" + strings.ToLower(operation)
		var predicate string
		switch operation {
		case "INSERT":
			predicate = "project_id=NEW.id"
		case "DELETE":
			predicate = "project_id=OLD.id"
		default:
			predicate = "project_id=OLD.id OR project_id=NEW.id"
		}
		sql := fmt.Sprintf("CREATE TRIGGER %s AFTER %s ON projects BEGIN UPDATE go_stable_daemon_routes SET state='dirty' WHERE state='active' AND task_id IN (SELECT id FROM sessions WHERE %s); END", name, operation, predicate)
		fences = append(fences, daemonRouteFence{name, sql})
	}
	// Submitted commits can affect project recovery without writing a project
	// or session row. Associate them through the owning project.
	for _, operation := range []string{"INSERT", "UPDATE", "DELETE"} {
		name := "go_route_fence_submitted_commits_" + strings.ToLower(operation)
		var predicate string
		switch operation {
		case "INSERT":
			predicate = "project_id=NEW.project_id"
		case "DELETE":
			predicate = "project_id=OLD.project_id"
		default:
			predicate = "project_id=OLD.project_id OR project_id=NEW.project_id"
		}
		sql := fmt.Sprintf("CREATE TRIGGER %s AFTER %s ON submitted_commits BEGIN UPDATE go_stable_daemon_routes SET state='dirty' WHERE state='active' AND task_id IN (SELECT id FROM sessions WHERE %s); END", name, operation, predicate)
		fences = append(fences, daemonRouteFence{name, sql})
	}
	// Boss state carries global authority and can change without touching a
	// task row. Invalidate every route, including one being prepared or
	// temporarily dirtied by a checkpoint, so that a same-transaction Boss
	// write cannot be mistaken for a recertifiable task-only write.
	for _, table := range []string{"boss_coordinator", "boss_payloads", "boss_records"} {
		for _, operation := range []string{"INSERT", "UPDATE", "DELETE"} {
			name := "go_route_fence_" + table + "_" + strings.ToLower(operation)
			sql := fmt.Sprintf("CREATE TRIGGER %s AFTER %s ON %s BEGIN UPDATE go_stable_daemon_routes SET state='invalid' WHERE state IN ('active','dirty','preparing'); END", name, operation, table)
			fences = append(fences, daemonRouteFence{name, sql})
		}
	}
	// REPLACE can delete a conflicting row without firing DELETE triggers.
	// Mark its previous task as well as the task named by the new row.
	for _, table := range []struct{ name, key, owner string }{{"messages", "id", "session_id"}, {"stable_runtime_receipts", "request_id", "session_id"}, {"wireframe_discussions", "id", "task_id"}} {
		for _, operation := range []string{"INSERT", "UPDATE"} {
			name := "go_route_fence_" + table.name + "_replace_" + strings.ToLower(operation)
			sql := fmt.Sprintf("CREATE TRIGGER %s BEFORE %s ON %s BEGIN UPDATE go_stable_daemon_routes SET state='dirty' WHERE state='active' AND task_id IN (SELECT %s FROM %s WHERE %s=NEW.%s); END", name, operation, table.name, table.owner, table.name, table.key, table.key)
			fences = append(fences, daemonRouteFence{name, sql})
		}
	}
	return fences
}

// daemonRouteFencesPresent detects missing or modified triggers. Callers that
// need authority must check this in the same snapshot as the route record.
func daemonRouteFencesPresent(ctx context.Context, conn *sql.Conn) (bool, error) {
	expected := make(map[string]string)
	for _, item := range daemonRouteFences() {
		expected[item.name] = item.sql
	}
	rows, err := conn.QueryContext(ctx, `SELECT name,sql FROM sqlite_master WHERE type='trigger' AND name GLOB 'go_route_fence_*'`)
	if err != nil {
		return false, err
	}
	defer rows.Close()
	for rows.Next() {
		var name, sql string
		if err := rows.Scan(&name, &sql); err != nil {
			return false, err
		}
		want, ok := expected[name]
		if !ok || sql != want {
			return false, errors.New("daemon route write fence changed")
		}
		delete(expected, name)
	}
	if err := rows.Err(); err != nil {
		return false, err
	}
	return len(expected) == 0, nil
}

// ensureDaemonRouteSchema installs task-write fences inside a write
// transaction. Missing fences invalidate older active records before the
// fences are installed; a modified fence is never silently replaced.
func ensureDaemonRouteSchema(ctx context.Context, conn *sql.Conn) error {
	if _, err := conn.ExecContext(ctx, daemonRouteSchema); err != nil {
		return err
	}
	for _, column := range []struct{ name, sqlType string }{{"controller_epoch", "TEXT"}, {"write_fence_version", "INTEGER"}, {"checkpoint_pending", "INTEGER NOT NULL DEFAULT 0"}} {
		var exists bool
		if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM pragma_table_info('go_stable_daemon_routes') WHERE name=?)`, column.name).Scan(&exists); err != nil {
			return err
		}
		if !exists {
			if _, err := conn.ExecContext(ctx, `ALTER TABLE go_stable_daemon_routes ADD COLUMN `+column.name+` `+column.sqlType); err != nil {
				return err
			}
		}
	}
	fences := daemonRouteFences()
	missing := false
	for _, item := range fences {
		var stored string
		err := conn.QueryRowContext(ctx, `SELECT sql FROM sqlite_master WHERE type='trigger' AND name=?`, item.name).Scan(&stored)
		if errors.Is(err, sql.ErrNoRows) {
			missing = true
			continue
		}
		if err != nil {
			return err
		}
		if stored != item.sql {
			return errors.New("daemon route write fence changed")
		}
	}
	if missing {
		if _, err := conn.ExecContext(ctx, `UPDATE go_stable_daemon_routes SET state='dirty' WHERE state='active'`); err != nil {
			return err
		}
		for _, item := range fences {
			if _, err := conn.ExecContext(ctx, strings.Replace(item.sql, "CREATE TRIGGER ", "CREATE TRIGGER IF NOT EXISTS ", 1)); err != nil {
				return err
			}
		}
	}
	return nil
}

// ClaimDaemonRouteEpoch advances all matching active route records together
// after this daemon acquires the next host controller epoch. The caller must
// hold the exclusive data-directory lock and invoke this before attaching any
// tasks. A missing epoch, an intervening acquisition, a changed host, or an
// interrupted preparation leaves the corresponding record ineligible.
// This establishes host-controller continuity only; it is not sufficient by
// itself to authorize restoration after other storage or authority changes.
func (m *StableRuntimeManager) ClaimDaemonRouteEpoch(ctx context.Context, root, credential string, hello runtimeipc.ClientHello) (int64, error) {
	if m == nil || m.live == nil || m.live.db == nil || m.controllers == nil {
		return 0, errors.New("stable runtime manager is not initialized")
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.routeLineageClosed || len(m.attachments) != 0 {
		return 0, errors.New("daemon route lineage must precede task attachment")
	}
	owner, err := m.controllers.Get(ctx, root, credential, hello)
	if err != nil {
		return 0, err
	}
	namespace, instance := owner.Identity()
	var count int64
	err = owner.WithIngressControl(ctx, func() error {
		m.live.writeMu.Lock()
		defer m.live.writeMu.Unlock()
		conn, err := m.live.db.Conn(ctx)
		if err != nil {
			return err
		}
		defer conn.Close()
		count, err = claimStableDaemonRouteEpoch(ctx, conn, namespace, instance, owner.Grant().Epoch)
		return err
	})
	return count, err
}

func claimStableDaemonRouteEpoch(ctx context.Context, conn *sql.Conn, namespace, instance string, epoch uint64) (int64, error) {
	if epoch < 2 || namespace == "" {
		return 0, nil
	}
	id, err := wireuuid.Normalize(instance)
	if err != nil || id != instance {
		return 0, errors.New("invalid runtime host identity")
	}
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		return 0, err
	}
	defer conn.ExecContext(context.Background(), `ROLLBACK`)
	if err = ensureDaemonRouteSchema(ctx, conn); err != nil {
		return 0, err
	}
	recovered, err := recoverAbandonedReadRoutes(ctx, conn, namespace, instance, epoch)
	if err != nil {
		return 0, err
	}
	if err = captureRenameRouteClaims(ctx, conn, namespace, instance, epoch); err != nil {
		return 0, err
	}
	if err = captureAgentSteerRouteClaims(ctx, conn, namespace, instance, epoch); err != nil {
		return 0, err
	}
	result, err := conn.ExecContext(ctx, `UPDATE go_stable_daemon_routes SET controller_epoch=? WHERE namespace=? AND runtime_instance=? AND state='active' AND write_fence_version=5 AND checkpoint_pending=0 AND controller_epoch=? AND EXISTS(SELECT 1 FROM stable_runtime_links l WHERE l.session_id=go_stable_daemon_routes.task_id AND l.namespace=go_stable_daemon_routes.namespace AND l.runtime_instance=go_stable_daemon_routes.runtime_instance AND l.runtime_session_id=go_stable_daemon_routes.host_session_id AND l.generation=go_stable_daemon_routes.generation AND l.status='live')`, strconv.FormatUint(epoch, 10), namespace, instance, strconv.FormatUint(epoch-1, 10))
	if err != nil {
		return 0, err
	}
	count, err := result.RowsAffected()
	if err != nil {
		return 0, err
	}
	if _, err = conn.ExecContext(ctx, `COMMIT`); err != nil {
		return 0, err
	}
	return count + recovered, nil
}

// LoadActiveDaemonRoute returns a runtime identity only when the stored host
// link still matches. Missing, interrupted and legacy records return no route.
// This is evidence only: it does not prove uninterrupted Go ownership across
// a Rust rollback or authorize attaching to a surviving host on its own.
func LoadActiveDaemonRoute(ctx context.Context, conn *sql.Conn, task string) (string, error) {
	if _, err := conn.ExecContext(ctx, `BEGIN`); err != nil {
		return "", err
	}
	defer conn.ExecContext(context.Background(), `ROLLBACK`)
	return LoadActiveDaemonRouteInTransaction(ctx, conn, task)
}

// LoadActiveDaemonRouteInTransaction reads the certified route using the
// caller's transaction so it can verify ownership before a dependent write.
func LoadActiveDaemonRouteInTransaction(ctx context.Context, conn *sql.Conn, task string) (string, error) {
	id, err := wireuuid.Normalize(task)
	if err != nil || id != task {
		return "", errors.New("invalid task identity")
	}
	present, err := daemonRouteFencesPresent(ctx, conn)
	if err != nil || !present {
		return "", err
	}
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_daemon_routes')`).Scan(&exists); err != nil || !exists {
		return "", err
	}
	var hasFence bool
	if err := conn.QueryRowContext(ctx, `SELECT count(*)=2 FROM pragma_table_info('go_stable_daemon_routes') WHERE name IN ('write_fence_version','checkpoint_pending')`).Scan(&hasFence); err != nil || !hasFence {
		return "", err
	}
	var runtime string
	err = conn.QueryRowContext(ctx, `SELECT d.daemon_runtime_id FROM go_stable_daemon_routes d JOIN stable_runtime_links l ON l.session_id=d.task_id AND l.namespace=d.namespace AND l.runtime_instance=d.runtime_instance AND l.runtime_session_id=d.host_session_id AND l.generation=d.generation AND l.status='live' WHERE d.task_id=? AND d.state='active' AND d.write_fence_version=5 AND d.checkpoint_pending=0`, task).Scan(&runtime)
	if errors.Is(err, sql.ErrNoRows) {
		return "", nil
	}
	if err != nil {
		return "", err
	}
	normal, err := wireuuid.Normalize(runtime)
	if err != nil || normal != runtime || runtime == "00000000-0000-0000-0000-000000000000" {
		return "", errors.New("invalid stored daemon runtime identity")
	}
	return runtime, nil
}

// LoadDaemonRouteForEpoch returns only an active route explicitly claimed by
// the supplied host controller epoch. Callers must still verify the host and
// attachment before publishing or executing commands under this identity.
func LoadDaemonRouteForEpoch(ctx context.Context, conn *sql.Conn, task, namespace, instance string, epoch uint64) (string, error) {
	if epoch == 0 {
		return "", nil
	}
	id, err := wireuuid.Normalize(task)
	if err != nil || id != task {
		return "", errors.New("invalid task identity")
	}
	host, err := wireuuid.Normalize(instance)
	if err != nil || host != instance || namespace == "" {
		return "", errors.New("invalid runtime host identity")
	}
	if _, err := conn.ExecContext(ctx, `BEGIN`); err != nil {
		return "", err
	}
	defer conn.ExecContext(context.Background(), `ROLLBACK`)
	present, err := daemonRouteFencesPresent(ctx, conn)
	if err != nil || !present {
		return "", err
	}
	var hasEpoch bool
	if err := conn.QueryRowContext(ctx, `SELECT count(*)=3 FROM pragma_table_info('go_stable_daemon_routes') WHERE name IN ('controller_epoch','write_fence_version','checkpoint_pending')`).Scan(&hasEpoch); err != nil || !hasEpoch {
		return "", err
	}
	var runtime string
	err = conn.QueryRowContext(ctx, `SELECT d.daemon_runtime_id FROM go_stable_daemon_routes d JOIN stable_runtime_links l ON l.session_id=d.task_id AND l.namespace=d.namespace AND l.runtime_instance=d.runtime_instance AND l.runtime_session_id=d.host_session_id AND l.generation=d.generation AND l.status='live' WHERE d.task_id=? AND d.namespace=? AND d.runtime_instance=? AND d.state='active' AND d.write_fence_version=5 AND d.checkpoint_pending=0 AND d.controller_epoch=?`, task, namespace, instance, strconv.FormatUint(epoch, 10)).Scan(&runtime)
	if errors.Is(err, sql.ErrNoRows) {
		return "", nil
	}
	if err != nil {
		return "", err
	}
	normal, err := wireuuid.Normalize(runtime)
	if err != nil || normal != runtime || runtime == "00000000-0000-0000-0000-000000000000" {
		return "", errors.New("invalid stored daemon runtime identity")
	}
	return runtime, nil
}

// daemonRouteCleanAtWriteStart runs inside an immediate transaction. It never
// upgrades a previously dirty route. Missing fences invalidate the route;
// changed fences abort the write rather than being silently repaired.
func daemonRouteCleanAtWriteStart(ctx context.Context, conn *sql.Conn, row StableLink, epoch uint64, pending bool) (bool, error) {
	var columns int
	if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM pragma_table_info('go_stable_daemon_routes') WHERE name IN ('write_fence_version','checkpoint_pending')`).Scan(&columns); err != nil || columns != 2 {
		return false, err
	}
	present, err := daemonRouteFencesPresent(ctx, conn)
	if err != nil {
		return false, err
	}
	if !present {
		_, err = conn.ExecContext(ctx, `UPDATE go_stable_daemon_routes SET state='dirty' WHERE task_id=? AND state='active'`, row.SessionID)
		return false, err
	}
	if epoch == 0 {
		return false, nil
	}
	var eligible bool
	err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_daemon_routes WHERE task_id=? AND namespace=? AND runtime_instance=? AND host_session_id=? AND generation=? AND controller_epoch=? AND state='active' AND write_fence_version=5 AND checkpoint_pending=?)`, row.SessionID, row.Namespace, row.RuntimeInstance, row.RuntimeSessionID, int64(row.Generation), strconv.FormatUint(epoch, 10), pending).Scan(&eligible)
	return eligible, err
}

// finishDaemonRouteWrite restores only a route known to be clean at the start
// of this transaction. The verified write must have dirtied it first.
func finishDaemonRouteWrite(ctx context.Context, conn *sql.Conn, row StableLink, epoch uint64, pending bool) error {
	result, err := conn.ExecContext(ctx, `UPDATE go_stable_daemon_routes SET state='active',checkpoint_pending=? WHERE task_id=? AND namespace=? AND runtime_instance=? AND host_session_id=? AND generation=? AND controller_epoch=? AND state='dirty' AND write_fence_version=5`, pending, row.SessionID, row.Namespace, row.RuntimeInstance, row.RuntimeSessionID, int64(row.Generation), strconv.FormatUint(epoch, 10))
	if err != nil {
		return err
	}
	count, err := result.RowsAffected()
	if err != nil || count != 1 {
		return errors.New("daemon checkpoint route changed")
	}
	return nil
}
