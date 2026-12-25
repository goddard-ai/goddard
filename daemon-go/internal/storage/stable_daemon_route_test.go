package storage

import (
	"context"
	"path/filepath"
	"testing"
)

func TestDaemonRouteRequiresActivatedMatchingLink(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: "10000000-0000-4000-8000-000000000001", Namespace: "host", RuntimeSessionID: "10000000-0000-4000-8000-000000000002", RuntimeInstance: "10000000-0000-4000-8000-000000000003", Generation: 1, Status: "live"}
	const oldRuntime = "10000000-0000-4000-8000-000000000004"
	const newRuntime = "10000000-0000-4000-8000-000000000005"
	if err := SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	check := func(want string) {
		t.Helper()
		got, err := LoadActiveDaemonRoute(ctx, conn, row.SessionID)
		if err != nil || got != want {
			t.Fatalf("active route = %q, want %q: %v", got, want, err)
		}
	}
	check("") // Legacy stores cannot invent a desktop runtime.
	if err := writeStableDaemonRoute(ctx, conn, row, oldRuntime, 7, false); err != nil {
		t.Fatal(err)
	}
	check("")
	if err := writeStableDaemonRoute(ctx, conn, row, newRuntime, 7, true); err == nil {
		t.Fatal("different runtime activated")
	}
	if err := writeStableDaemonRoute(ctx, conn, row, oldRuntime, 7, true); err != nil {
		t.Fatal(err)
	}
	check(oldRuntime)
	// A transfer is fenced until the replacement's supervision is ready.
	if err := writeStableDaemonRoute(ctx, conn, row, newRuntime, 7, false); err != nil {
		t.Fatal(err)
	}
	check("")
	if err := writeStableDaemonRoute(ctx, conn, row, oldRuntime, 7, true); err == nil {
		t.Fatal("old runtime reactivated")
	}
	if _, err := conn.ExecContext(ctx, `CREATE TRIGGER reject_route_activation BEFORE UPDATE ON go_stable_daemon_routes WHEN NEW.state='active' BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if err := writeStableDaemonRoute(ctx, conn, row, newRuntime, 7, true); err == nil {
		t.Fatal("failed activation accepted")
	}
	check("")
	if _, err := conn.ExecContext(ctx, `DROP TRIGGER reject_route_activation`); err != nil {
		t.Fatal(err)
	}
	if err := writeStableDaemonRoute(ctx, conn, row, newRuntime, 7, true); err != nil {
		t.Fatal(err)
	}
	check(newRuntime)
	changed := row
	changed.RuntimeInstance = "10000000-0000-4000-8000-000000000006"
	if err := SaveStableLink(ctx, conn, changed); err != nil {
		t.Fatal(err)
	}
	check("")
	if err := writeStableDaemonRoute(ctx, conn, row, oldRuntime, 7, false); err == nil {
		t.Fatal("stale host wrote route")
	}
	if err := writeStableDaemonRoute(ctx, conn, changed, newRuntime, 7, false); err != nil {
		t.Fatal(err)
	}
	if err := writeStableDaemonRoute(ctx, conn, changed, newRuntime, 7, true); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	if err := deleteStoredSessionRows(ctx, conn, row.SessionID); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `COMMIT`); err != nil {
		t.Fatal(err)
	}
	check("")
	var count int
	if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_daemon_routes WHERE task_id=?`, row.SessionID).Scan(&count); err != nil || count != 0 {
		t.Fatalf("deleted route remains: %d %v", count, err)
	}
}

func TestDaemonRouteEpochClaimIsAtomicAndRequiresImmediatePredecessor(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	rows := []StableLink{
		{SessionID: "10000000-0000-4000-8000-000000000011", Namespace: "host", RuntimeSessionID: "10000000-0000-4000-8000-000000000021", RuntimeInstance: "10000000-0000-4000-8000-000000000031", Generation: 1, Status: "live"},
		{SessionID: "10000000-0000-4000-8000-000000000012", Namespace: "host", RuntimeSessionID: "10000000-0000-4000-8000-000000000022", RuntimeInstance: "10000000-0000-4000-8000-000000000031", Generation: 1, Status: "live"},
		{SessionID: "10000000-0000-4000-8000-000000000013", Namespace: "host", RuntimeSessionID: "10000000-0000-4000-8000-000000000023", RuntimeInstance: "10000000-0000-4000-8000-000000000031", Generation: 1, Status: "live"},
	}
	const runtime = "10000000-0000-4000-8000-000000000041"
	for i, row := range rows {
		if err := SaveStableLink(ctx, conn, row); err != nil {
			t.Fatal(err)
		}
		if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, false); err != nil {
			t.Fatal(err)
		}
		if i < 2 {
			if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, true); err != nil {
				t.Fatal(err)
			}
		}
	}
	claim := func(namespace, instance string, epoch uint64, want int64) {
		t.Helper()
		got, err := claimStableDaemonRouteEpoch(ctx, conn, namespace, instance, epoch)
		if err != nil || got != want {
			t.Fatalf("epoch %d claim = %d, want %d: %v", epoch, got, want, err)
		}
	}
	claim("foreign", rows[0].RuntimeInstance, 8, 0)
	claim("host", "10000000-0000-4000-8000-000000000032", 8, 0)
	claim("host", rows[0].RuntimeInstance, 9, 0) // An intervening controller is not Go lineage.
	if _, err := conn.ExecContext(ctx, `CREATE TRIGGER reject_epoch_claim BEFORE UPDATE ON go_stable_daemon_routes WHEN OLD.task_id='10000000-0000-4000-8000-000000000012' BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if _, err := claimStableDaemonRouteEpoch(ctx, conn, "host", rows[0].RuntimeInstance, 8); err == nil {
		t.Fatal("partial claim accepted")
	}
	for _, row := range rows[:2] {
		if got, err := LoadDaemonRouteForEpoch(ctx, conn, row.SessionID, row.Namespace, row.RuntimeInstance, 7); err != nil || got != runtime {
			t.Fatalf("failed claim changed prior epoch: %q %v", got, err)
		}
	}
	if _, err := conn.ExecContext(ctx, `DROP TRIGGER reject_epoch_claim`); err != nil {
		t.Fatal(err)
	}
	claim("host", rows[0].RuntimeInstance, 8, 2)
	for _, host := range []struct{ namespace, instance string }{
		{"foreign", rows[0].RuntimeInstance},
		{"host", "10000000-0000-4000-8000-000000000032"},
	} {
		got, err := LoadDaemonRouteForEpoch(ctx, conn, rows[0].SessionID, host.namespace, host.instance, 8)
		if err != nil || got != "" {
			t.Fatalf("foreign host read route: %q %v", got, err)
		}
	}
	for i, row := range rows {
		got, err := LoadDaemonRouteForEpoch(ctx, conn, row.SessionID, row.Namespace, row.RuntimeInstance, 8)
		if err != nil || (i < 2 && got != runtime) || (i == 2 && got != "") {
			t.Fatalf("claimed route %d: %q %v", i, got, err)
		}
	}
	claim("host", rows[0].RuntimeInstance, 8, 0)
	claim("host", rows[0].RuntimeInstance, 9, 2) // A crash after the claim can be retried by the next epoch.
	// Two startup claimers cannot both advance the same records.
	type outcome struct {
		count int64
		err   error
	}
	results := make(chan outcome, 2)
	for range 2 {
		go func() {
			other, err := db.Conn(ctx)
			if err != nil {
				results <- outcome{err: err}
				return
			}
			defer other.Close()
			n, err := claimStableDaemonRouteEpoch(ctx, other, "host", rows[0].RuntimeInstance, 10)
			results <- outcome{n, err}
		}()
	}
	first, second := <-results, <-results
	if first.err != nil || second.err != nil || first.count+second.count != 2 || (first.count != 0 && second.count != 0) {
		t.Fatalf("competing claims: %+v %+v", first, second)
	}
}

func TestLegacyDaemonRouteDoesNotGainEpochAuthority(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `CREATE TABLE go_stable_daemon_routes (task_id TEXT PRIMARY KEY, namespace TEXT NOT NULL, runtime_instance TEXT NOT NULL, host_session_id TEXT NOT NULL, generation INTEGER NOT NULL, daemon_runtime_id TEXT NOT NULL, state TEXT NOT NULL)`); err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: "10000000-0000-4000-8000-000000000011", Namespace: "host", RuntimeSessionID: "10000000-0000-4000-8000-000000000021", RuntimeInstance: "10000000-0000-4000-8000-000000000031", Generation: 1, Status: "live"}
	if err := SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_daemon_routes VALUES(?,?,?,?,?,?,'active')`, row.SessionID, row.Namespace, row.RuntimeInstance, row.RuntimeSessionID, 1, "10000000-0000-4000-8000-000000000041"); err != nil {
		t.Fatal(err)
	}
	got, err := claimStableDaemonRouteEpoch(ctx, conn, row.Namespace, row.RuntimeInstance, 8)
	if err != nil || got != 0 {
		t.Fatalf("legacy record claimed: %d %v", got, err)
	}
	if route, err := LoadDaemonRouteForEpoch(ctx, conn, row.SessionID, row.Namespace, row.RuntimeInstance, 8); err != nil || route != "" {
		t.Fatalf("legacy route restored: %q %v", route, err)
	}
}

func TestDaemonRouteWriteFencesInvalidateOlderWriter(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	const task = "10000000-0000-4000-8000-000000000011"
	const runtime = "10000000-0000-4000-8000-000000000041"
	row := StableLink{SessionID: task, Namespace: "host", RuntimeSessionID: "10000000-0000-4000-8000-000000000021", RuntimeInstance: "10000000-0000-4000-8000-000000000031", Generation: 1, Status: "live"}
	if _, err := conn.ExecContext(ctx, `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at) VALUES(?,?,?,?,?,?,?)`, task, "project", "original", "codex", "working", 1, 1); err != nil {
		t.Fatal(err)
	}
	if err := SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, false); err != nil {
		t.Fatal(err)
	}
	if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, true); err != nil {
		t.Fatal(err)
	}
	oldWriter, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer oldWriter.Close()
	if _, err := oldWriter.ExecContext(ctx, `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at) VALUES(?,?,?,?,?,?,?)`, "10000000-0000-4000-8000-000000000012", "project", "other", "codex", "idle", 1, 1); err != nil {
		t.Fatal(err)
	}
	if route, err := LoadActiveDaemonRoute(ctx, conn, task); err != nil || route != runtime {
		t.Fatalf("unrelated task invalidated route: %q %v", route, err)
	}
	for _, tc := range []struct {
		name, query string
		args        []any
	}{
		{"session", `UPDATE sessions SET title='changed' WHERE id=?`, []any{task}},
		{"details", `INSERT INTO session_details(session_id,data) VALUES(?,?)`, []any{task, `{}`}},
		{"messages", `INSERT INTO messages(id,session_id,position,role,content,created_at,streaming) VALUES(?,?,?,?,?,?,?)`, []any{"message", task, 0, "user", "hello", 1, 0}},
		{"heads", `INSERT INTO transcript_heads(session_id,revision,entry_count,message_count) VALUES(?,?,?,?)`, []any{task, 1, 0, 0}},
		{"entries", `INSERT INTO transcript_entries(session_id,seq,entry_id,kind,after_message,revision,fingerprint) VALUES(?,?,?,?,?,?,?)`, []any{task, 1, "entry", "message", 0, 1, 1}},
		{"payloads", `INSERT INTO transcript_payloads(session_id,entry_id,field,revision,fingerprint,bytes,content) VALUES(?,?,?,?,?,?,?)`, []any{task, "entry", "content", 1, 1, 1, []byte("x")}},
		{"turns", `INSERT INTO transcript_turns(session_id,turn_id,turn_count,position,data) VALUES(?,?,?,?,?)`, []any{task, "turn", 1, 0, `{}`}},
		{"runtime link", `UPDATE stable_runtime_links SET applied_seq=1 WHERE session_id=?`, []any{task}},
		{"runtime receipt", `INSERT INTO stable_runtime_receipts(request_id,session_id,generation,class,outcome,recorded_at) VALUES(?,?,?,?,?,?)`, []any{"request", task, 1, "cli", `{}`, 1}},
		{"wireframe discussion", `INSERT INTO wireframe_discussions(id,task_id,document_id,path,revision,data) VALUES(?,?,?,?,?,?)`, []any{"discussion", task, "document", "draft", "1", `{}`}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if _, err := oldWriter.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
				t.Fatal(err)
			}
			if _, err := oldWriter.ExecContext(ctx, tc.query, tc.args...); err != nil {
				t.Fatal(err)
			}
			var state string
			if err := oldWriter.QueryRowContext(ctx, `SELECT state FROM go_stable_daemon_routes WHERE task_id=?`, task).Scan(&state); err != nil || state != "dirty" {
				t.Fatalf("write was not fenced: %q %v", state, err)
			}
			if _, err := oldWriter.ExecContext(ctx, `ROLLBACK`); err != nil {
				t.Fatal(err)
			}
		})
	}
	// Reverting the visible data does not restore lineage after another owner wrote.
	if _, err := oldWriter.ExecContext(ctx, `UPDATE sessions SET title='changed' WHERE id=?`, task); err != nil {
		t.Fatal(err)
	}
	if _, err := oldWriter.ExecContext(ctx, `UPDATE sessions SET title='original' WHERE id=?`, task); err != nil {
		t.Fatal(err)
	}
	if got, err := claimStableDaemonRouteEpoch(ctx, conn, row.Namespace, row.RuntimeInstance, 8); err != nil || got != 0 {
		t.Fatalf("changed task claimed: %d %v", got, err)
	}
	if route, err := LoadDaemonRouteForEpoch(ctx, conn, task, row.Namespace, row.RuntimeInstance, 8); err != nil || route != "" {
		t.Fatalf("changed task restored: %q %v", route, err)
	}
	// If an older migration removes a trigger, installing it again cannot
	// retroactively certify writes that happened while it was absent.
	if err := writeStableDaemonRoute(ctx, conn, row, runtime, 8, false); err != nil {
		t.Fatal(err)
	}
	if err := writeStableDaemonRoute(ctx, conn, row, runtime, 8, true); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `DROP TRIGGER go_route_fence_messages_update`); err != nil {
		t.Fatal(err)
	}
	if route, err := LoadActiveDaemonRoute(ctx, conn, task); err != nil || route != "" {
		t.Fatalf("missing fence authorized route: %q %v", route, err)
	}
	if got, err := claimStableDaemonRouteEpoch(ctx, conn, row.Namespace, row.RuntimeInstance, 9); err != nil || got != 0 {
		t.Fatalf("missing fence claimed: %d %v", got, err)
	}
	var state string
	if err := conn.QueryRowContext(ctx, `SELECT state FROM go_stable_daemon_routes WHERE task_id=?`, task).Scan(&state); err != nil || state != "dirty" {
		t.Fatalf("missing fence did not invalidate: %q %v", state, err)
	}
	if err := writeStableDaemonRoute(ctx, conn, row, runtime, 9, false); err != nil {
		t.Fatal(err)
	}
	if err := writeStableDaemonRoute(ctx, conn, row, runtime, 9, true); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `DROP TRIGGER go_route_fence_messages_update`); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `CREATE TRIGGER go_route_fence_messages_update AFTER UPDATE ON messages BEGIN SELECT 1; END`); err != nil {
		t.Fatal(err)
	}
	if _, err := LoadActiveDaemonRoute(ctx, conn, task); err == nil {
		t.Fatal("modified fence was trusted")
	}
	if _, err := claimStableDaemonRouteEpoch(ctx, conn, row.Namespace, row.RuntimeInstance, 10); err == nil {
		t.Fatal("modified fence was replaced or trusted")
	}
}

func TestDaemonRouteWriteFencesCoverReplaceConflicts(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	tasks := []string{"10000000-0000-4000-8000-000000000011", "10000000-0000-4000-8000-000000000012"}
	for i, task := range tasks {
		if _, err := conn.ExecContext(ctx, `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at) VALUES(?,?,?,?,?,?,?)`, task, "project", "original", "codex", "working", 1, 1); err != nil {
			t.Fatal(err)
		}
		if _, err := conn.ExecContext(ctx, `INSERT INTO messages(id,session_id,position,role,content,created_at,streaming) VALUES(?,?,?,?,?,?,?)`, []string{"message-a", "message-b"}[i], task, 0, "user", "hello", 1, 0); err != nil {
			t.Fatal(err)
		}
		if _, err := conn.ExecContext(ctx, `INSERT INTO stable_runtime_receipts(request_id,session_id,generation,class,outcome,recorded_at) VALUES(?,?,?,?,?,?)`, []string{"receipt-a", "receipt-b"}[i], task, 1, "cli", `{}`, 1); err != nil {
			t.Fatal(err)
		}
		if _, err := conn.ExecContext(ctx, `INSERT INTO wireframe_discussions(id,task_id,document_id,path,revision,data) VALUES(?,?,?,?,?,?)`, []string{"discussion-a", "discussion-b"}[i], task, "doc", "draft", "1", `{}`); err != nil {
			t.Fatal(err)
		}
		row := StableLink{SessionID: task, Namespace: "host", RuntimeSessionID: []string{"10000000-0000-4000-8000-000000000021", "10000000-0000-4000-8000-000000000022"}[i], RuntimeInstance: "10000000-0000-4000-8000-000000000031", Generation: 1, Status: "live"}
		if err := SaveStableLink(ctx, conn, row); err != nil {
			t.Fatal(err)
		}
		if err := writeStableDaemonRoute(ctx, conn, row, "10000000-0000-4000-8000-000000000041", 7, false); err != nil {
			t.Fatal(err)
		}
		if err := writeStableDaemonRoute(ctx, conn, row, "10000000-0000-4000-8000-000000000041", 7, true); err != nil {
			t.Fatal(err)
		}
	}
	for _, tc := range []struct {
		name, query string
		args        []any
	}{
		{"replace message", `INSERT OR REPLACE INTO messages(id,session_id,position,role,content,created_at,streaming) VALUES(?,?,?,?,?,?,?)`, []any{"message-a", tasks[1], 0, "user", "new", 1, 0}},
		{"update replace message", `UPDATE OR REPLACE messages SET id=? WHERE id=?`, []any{"message-a", "message-b"}},
		{"replace receipt", `INSERT OR REPLACE INTO stable_runtime_receipts(request_id,session_id,generation,class,outcome,recorded_at) VALUES(?,?,?,?,?,?)`, []any{"receipt-a", tasks[1], 1, "cli", `{}`, 1}},
		{"update replace receipt", `UPDATE OR REPLACE stable_runtime_receipts SET request_id=? WHERE request_id=?`, []any{"receipt-a", "receipt-b"}},
		{"replace discussion", `INSERT OR REPLACE INTO wireframe_discussions(id,task_id,document_id,path,revision,data) VALUES(?,?,?,?,?,?)`, []any{"discussion-a", tasks[1], "doc", "draft", "2", `{}`}},
		{"update replace discussion", `UPDATE OR REPLACE wireframe_discussions SET id=? WHERE id=?`, []any{"discussion-a", "discussion-b"}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if _, err := conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
				t.Fatal(err)
			}
			if _, err := conn.ExecContext(ctx, tc.query, tc.args...); err != nil {
				t.Fatal(err)
			}
			var count int
			if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_daemon_routes WHERE state='dirty' AND task_id IN (?,?)`, tasks[0], tasks[1]).Scan(&count); err != nil || count != 2 {
				t.Fatalf("conflicting task routes not invalidated: %d %v", count, err)
			}
			if _, err := conn.ExecContext(ctx, `ROLLBACK`); err != nil {
				t.Fatal(err)
			}
		})
	}
}

func TestDaemonRouteProjectWritesFenceAssociatedSessions(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	projects := []string{"project-a", "project-b"}
	tasks := []string{"10000000-0000-4000-8000-000000000011", "10000000-0000-4000-8000-000000000012"}
	for i, project := range projects {
		if _, err := conn.ExecContext(ctx, `INSERT INTO projects(id,name,path,position,created_at) VALUES(?,?,?,?,?)`, project, project, "/"+project, i, 1); err != nil {
			t.Fatal(err)
		}
		if _, err := conn.ExecContext(ctx, `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at) VALUES(?,?,?,?,?,?,?)`, tasks[i], project, "original", "codex", "idle", 1, 1); err != nil {
			t.Fatal(err)
		}
		if _, err := conn.ExecContext(ctx, `INSERT INTO submitted_commits(project_id,sha,submitted_at,data) VALUES(?,?,?,?)`, project, "existing", 1, `{}`); err != nil {
			t.Fatal(err)
		}
		row := StableLink{SessionID: tasks[i], Namespace: "host", RuntimeSessionID: []string{"10000000-0000-4000-8000-000000000021", "10000000-0000-4000-8000-000000000022"}[i], RuntimeInstance: "10000000-0000-4000-8000-000000000031", Generation: 1, Status: "live"}
		if err := SaveStableLink(ctx, conn, row); err != nil {
			t.Fatal(err)
		}
		if err := writeStableDaemonRoute(ctx, conn, row, "10000000-0000-4000-8000-000000000041", 7, false); err != nil {
			t.Fatal(err)
		}
		if err := writeStableDaemonRoute(ctx, conn, row, "10000000-0000-4000-8000-000000000041", 7, true); err != nil {
			t.Fatal(err)
		}
	}
	for _, tc := range []struct {
		name, query string
		args        []any
		dirty       int
	}{
		{"update path", `UPDATE projects SET path='/new' WHERE id=?`, []any{projects[0]}, 1},
		{"delete", `DELETE FROM projects WHERE id=?`, []any{projects[0]}, 1},
		{"replace", `INSERT OR REPLACE INTO projects(id,name,path,position,created_at) VALUES(?,?,?,?,?)`, []any{projects[0], "new", "/new", 0, 1}, 1},
		{"move identity", `UPDATE OR REPLACE projects SET id=? WHERE id=?`, []any{projects[1], projects[0]}, 2},
		{"unrelated", `INSERT INTO projects(id,name,path,position,created_at) VALUES('other','other','/other',0,1)`, nil, 0},
		{"submit commit", `INSERT INTO submitted_commits(project_id,sha,submitted_at,data) VALUES(?,?,?,?)`, []any{projects[0], "new", 2, `{}`}, 1},
		{"edit commit", `UPDATE submitted_commits SET data='changed' WHERE project_id=?`, []any{projects[0]}, 1},
		{"delete commit", `DELETE FROM submitted_commits WHERE project_id=?`, []any{projects[0]}, 1},
		{"move commit", `UPDATE OR REPLACE submitted_commits SET project_id=? WHERE project_id=?`, []any{projects[1], projects[0]}, 2},
		{"unrelated commit", `INSERT INTO submitted_commits(project_id,sha,submitted_at,data) VALUES('other','sha',1,'{}')`, nil, 0},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if _, err := conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
				t.Fatal(err)
			}
			defer conn.ExecContext(ctx, `ROLLBACK`)
			if _, err := conn.ExecContext(ctx, tc.query, tc.args...); err != nil {
				t.Fatal(err)
			}
			var count int
			if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_daemon_routes WHERE state='dirty'`).Scan(&count); err != nil || count != tc.dirty {
				t.Fatalf("dirty routes = %d, want %d: %v", count, tc.dirty, err)
			}
		})
	}
	// Records created before project fences existed must not be trusted even
	// if a project changed before this version had a chance to install them.
	for _, op := range []string{"insert", "update", "delete"} {
		if _, err := conn.ExecContext(ctx, `DROP TRIGGER go_route_fence_projects_`+op); err != nil {
			t.Fatal(err)
		}
	}
	if _, err := conn.ExecContext(ctx, `UPDATE projects SET path='/unfenced' WHERE id=?`, projects[0]); err != nil {
		t.Fatal(err)
	}
	if route, err := LoadActiveDaemonRoute(ctx, conn, tasks[0]); err != nil || route != "" {
		t.Fatalf("missing project fence trusted an old route: %q %v", route, err)
	}
	if count, err := claimStableDaemonRouteEpoch(ctx, conn, "host", "10000000-0000-4000-8000-000000000031", 8); err != nil || count != 0 {
		t.Fatalf("old routes claimed after missing project fences: %d %v", count, err)
	}
	var dirty int
	if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_daemon_routes WHERE state='dirty'`).Scan(&dirty); err != nil || dirty != 2 {
		t.Fatalf("old routes were not invalidated on fence installation: %d %v", dirty, err)
	}
}

func TestDaemonRouteUpgradeDoesNotTrustUnfencedDiscussionOrCommits(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	const task = "10000000-0000-4000-8000-000000000011"
	const instance = "10000000-0000-4000-8000-000000000031"
	row := StableLink{SessionID: task, Namespace: "host", RuntimeSessionID: "10000000-0000-4000-8000-000000000021", RuntimeInstance: instance, Generation: 1, Status: "live"}
	if _, err := conn.ExecContext(ctx, `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at) VALUES(?,?,?,?,?,?,?)`, task, "project", "task", "codex", "idle", 1, 1); err != nil {
		t.Fatal(err)
	}
	if err := SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	const runtime = "10000000-0000-4000-8000-000000000041"
	if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, false); err != nil {
		t.Fatal(err)
	}
	if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, true); err != nil {
		t.Fatal(err)
	}
	for _, op := range []string{"insert", "update", "delete"} {
		for _, table := range []string{"wireframe_discussions", "submitted_commits"} {
			if _, err := conn.ExecContext(ctx, `DROP TRIGGER go_route_fence_`+table+`_`+op); err != nil {
				t.Fatal(err)
			}
		}
	}
	for _, op := range []string{"insert", "update"} {
		if _, err := conn.ExecContext(ctx, `DROP TRIGGER go_route_fence_wireframe_discussions_replace_`+op); err != nil {
			t.Fatal(err)
		}
	}
	if _, err := conn.ExecContext(ctx, `UPDATE go_stable_daemon_routes SET write_fence_version=3 WHERE task_id=?`, task); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO wireframe_discussions(id,task_id,document_id,path,revision,data) VALUES('d',?,'doc','p','1','{}')`, task); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO submitted_commits(project_id,sha,submitted_at,data) VALUES('project','sha',1,'{}')`); err != nil {
		t.Fatal(err)
	}
	if route, err := LoadActiveDaemonRoute(ctx, conn, task); err != nil || route != "" {
		t.Fatalf("unfenced route trusted: %q %v", route, err)
	}
	if count, err := claimStableDaemonRouteEpoch(ctx, conn, "host", instance, 8); err != nil || count != 0 {
		t.Fatalf("unfenced route claimed: %d %v", count, err)
	}
	var state string
	if err := conn.QueryRowContext(ctx, `SELECT state FROM go_stable_daemon_routes WHERE task_id=?`, task).Scan(&state); err != nil || state != "dirty" {
		t.Fatalf("old route not invalidated: %q %v", state, err)
	}
}

func TestDaemonRouteBossWritesInvalidateAllOwners(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	for _, query := range []string{
		`INSERT INTO boss_coordinator(id,schema_version,revision,data) VALUES(1,1,1,'{}')`,
		`INSERT INTO boss_payloads(digest,data) VALUES('payload','{}')`,
		`INSERT INTO boss_records(collection,parent_id,id,position,data) VALUES('employees','root','employee',0,'{}')`,
	} {
		if _, err := conn.ExecContext(ctx, query); err != nil {
			t.Fatal(err)
		}
	}
	const runtime = "10000000-0000-4000-8000-000000000041"
	rows := []StableLink{
		{SessionID: "10000000-0000-4000-8000-000000000011", Namespace: "host", RuntimeSessionID: "10000000-0000-4000-8000-000000000021", RuntimeInstance: "10000000-0000-4000-8000-000000000031", Generation: 1, Status: "live"},
		{SessionID: "10000000-0000-4000-8000-000000000012", Namespace: "host", RuntimeSessionID: "10000000-0000-4000-8000-000000000022", RuntimeInstance: "10000000-0000-4000-8000-000000000031", Generation: 1, Status: "live"},
	}
	for _, row := range rows {
		if _, err := conn.ExecContext(ctx, `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at) VALUES(?,?,?,?,?,?,?)`, row.SessionID, "project", "task", "codex", "working", 1, 1); err != nil {
			t.Fatal(err)
		}
		if err := SaveStableLink(ctx, conn, row); err != nil {
			t.Fatal(err)
		}
		if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, false); err != nil {
			t.Fatal(err)
		}
		if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, true); err != nil {
			t.Fatal(err)
		}
	}
	for _, tc := range []struct{ name, query string }{
		{"coordinator insert", `INSERT INTO boss_coordinator VALUES(2,1,1,'{}')`},
		{"coordinator update", `UPDATE boss_coordinator SET revision=2 WHERE id=1`},
		{"coordinator delete", `DELETE FROM boss_coordinator WHERE id=1`},
		{"payload insert", `INSERT INTO boss_payloads VALUES('another','{}')`},
		{"payload update", `UPDATE boss_payloads SET data='[]' WHERE digest='payload'`},
		{"payload delete", `DELETE FROM boss_payloads WHERE digest='payload'`},
		{"record insert", `INSERT INTO boss_records(collection,parent_id,id,position,data) VALUES('employees','root','other',1,'{}')`},
		{"record update", `UPDATE boss_records SET lifecycle='done' WHERE id='employee'`},
		{"record delete", `DELETE FROM boss_records WHERE id='employee'`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if _, err := conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
				t.Fatal(err)
			}
			defer conn.ExecContext(context.Background(), `ROLLBACK`)
			// A global change must survive a dirty checkpoint as a distinct fence.
			if _, err := conn.ExecContext(ctx, `UPDATE go_stable_daemon_routes SET state='dirty' WHERE task_id=?`, rows[0].SessionID); err != nil {
				t.Fatal(err)
			}
			if err := CertifyBossSnapshotWrite(ctx, conn, tc.query); err != nil {
				t.Fatal(err)
			}
			var invalid int
			if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM go_stable_daemon_routes WHERE state='invalid'`).Scan(&invalid); err != nil || invalid != 2 {
				t.Fatalf("global write did not fence both routes: %d %v", invalid, err)
			}
			if err := finishDaemonRouteWrite(ctx, conn, rows[0], 7, false); err == nil {
				t.Fatal("checkpoint recertified global write")
			}
		})
	}
	for _, tc := range []struct{ name, trigger string }{
		{"extra write", `CREATE TRIGGER extra_boss_effect AFTER UPDATE ON boss_coordinator BEGIN UPDATE sessions SET title='changed'; END`},
		{"substitute invalidation", `CREATE TRIGGER extra_boss_effect BEFORE UPDATE ON boss_coordinator BEGIN UPDATE go_stable_daemon_routes SET state='invalid',daemon_runtime_id='changed' WHERE task_id='10000000-0000-4000-8000-000000000011'; END`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if _, err := conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
				t.Fatal(err)
			}
			defer conn.ExecContext(context.Background(), `ROLLBACK`)
			if _, err := conn.ExecContext(ctx, tc.trigger); err != nil {
				t.Fatal(err)
			}
			if err := CertifyBossSnapshotWrite(ctx, conn, `UPDATE boss_coordinator SET revision=2 WHERE id=1`); err == nil {
				t.Fatal("unexpected route or trigger effects were accepted")
			}
		})
	}
	t.Run("missing fence", func(t *testing.T) {
		if _, err := conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
			t.Fatal(err)
		}
		defer conn.ExecContext(context.Background(), `ROLLBACK`)
		if _, err := conn.ExecContext(ctx, `DROP TRIGGER go_route_fence_boss_coordinator_update`); err != nil {
			t.Fatal(err)
		}
		if err := CertifyBossSnapshotWrite(ctx, conn, `UPDATE boss_coordinator SET revision=2 WHERE id=1`); err == nil {
			t.Fatal("missing route fence was accepted")
		}
	})
	if err := writeStableDaemonRoute(ctx, conn, rows[0], runtime, 7, false); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `UPDATE boss_coordinator SET revision=2 WHERE id=1`); err != nil {
		t.Fatal(err)
	}
	if err := writeStableDaemonRoute(ctx, conn, rows[0], runtime, 7, true); err == nil {
		t.Fatal("activated route across global write during preparation")
	}
}

func TestDaemonRouteVersionFourCannotAuthorizeBossUnfencedRecovery(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	row := StableLink{SessionID: "10000000-0000-4000-8000-000000000011", Namespace: "host", RuntimeSessionID: "10000000-0000-4000-8000-000000000021", RuntimeInstance: "10000000-0000-4000-8000-000000000031", Generation: 1, Status: "live"}
	const runtime = "10000000-0000-4000-8000-000000000041"
	if _, err := conn.ExecContext(ctx, `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at) VALUES(?,?,?,?,?,?,?)`, row.SessionID, "project", "task", "codex", "working", 1, 1); err != nil {
		t.Fatal(err)
	}
	if err := SaveStableLink(ctx, conn, row); err != nil {
		t.Fatal(err)
	}
	if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, false); err != nil {
		t.Fatal(err)
	}
	if err := writeStableDaemonRoute(ctx, conn, row, runtime, 7, true); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `UPDATE go_stable_daemon_routes SET write_fence_version=4 WHERE task_id=?`, row.SessionID); err != nil {
		t.Fatal(err)
	}
	if got, err := LoadActiveDaemonRoute(ctx, conn, row.SessionID); err != nil || got != "" {
		t.Fatalf("old certificate accepted: %q %v", got, err)
	}
	if count, err := claimStableDaemonRouteEpoch(ctx, conn, row.Namespace, row.RuntimeInstance, 8); err != nil || count != 0 {
		t.Fatalf("old certificate claimed: %d %v", count, err)
	}
}
