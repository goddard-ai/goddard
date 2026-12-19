package storage

import (
	"context"
	"database/sql"
	"path/filepath"
	"reflect"
	"testing"
)

func requireMigrationCount(t *testing.T, conn *sql.Conn, migrations []Migration, want int) {
	t.Helper()
	if count, err := ApplyMigrations(context.Background(), conn, migrations); err != nil || count != want {
		t.Fatalf("applied %d migrations, want %d: %v", count, want, err)
	}
}

func migrationIndex(t *testing.T, migrations []Migration, tag string) int {
	t.Helper()
	for i, m := range migrations {
		if m.Tag == tag {
			return i
		}
	}
	t.Fatalf("missing migration %s", tag)
	return -1
}

func TestLegacyGeneratedTitleBecomesFallback(t *testing.T) {
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	migrations := repositoryMigrations(t)
	requireMigrationCount(t, conn, migrations[:1], 1)
	ctx := context.Background()
	if _, err := conn.ExecContext(ctx, `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at)
 VALUES('session-1','project-1','Investigate the parser','codex','idle',1,1)`); err != nil {
		t.Fatal(err)
	}
	requireMigrationCount(t, conn, migrations, len(migrations)-1)
	var title, fallback string
	if err := conn.QueryRowContext(ctx, "SELECT title,auto_title FROM sessions WHERE id='session-1'").Scan(&title, &fallback); err != nil || title != "New task" || fallback != "Investigate the parser" {
		t.Fatalf("title %q fallback %q: %v", title, fallback, err)
	}
}

func TestMissingWorkspaceMigrationBackfillsOnlyWorktree(t *testing.T) {
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	migrations := repositoryMigrations(t)
	i := migrationIndex(t, migrations, "0008_brainy_synch")
	// Leave a gap in the applied tags even though later migrations ran.
	withoutWorkspace := append(migrations[:i:i], migrations[i+1:]...)
	requireMigrationCount(t, conn, withoutWorkspace, len(withoutWorkspace))
	ctx := context.Background()
	for id, detail := range map[string]string{"work": `{"workspace":{"kind":"worktree","path":"/tmp/wt/task","name":"task","branch":"wt/task"}}`, "local": `{}`} {
		if _, err := conn.ExecContext(ctx, `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at)
 VALUES(?,'project-1','Task','codex','idle',1,1)`, id); err != nil {
			t.Fatal(err)
		}
		if _, err := conn.ExecContext(ctx, "INSERT INTO session_details(session_id,data) VALUES(?,?)", id, detail); err != nil {
			t.Fatal(err)
		}
	}
	requireMigrationCount(t, conn, migrations, 1)
	var work []byte
	var local sql.NullString
	if err := conn.QueryRowContext(ctx, `SELECT a.workspace,b.workspace FROM sessions a,sessions b WHERE a.id='work' AND b.id='local'`).Scan(&work, &local); err != nil {
		t.Fatal(err)
	}
	got, ok := decodeWorkspace(work)
	want := map[string]any{"kind": "worktree", "path": "/tmp/wt/task", "name": "task", "branch": "wt/task"}
	if !ok || !reflect.DeepEqual(got, want) || local.Valid {
		t.Fatalf("worktree %v local %v", got, local)
	}
}

func TestLegacyTaskConfigurationPreservesSelection(t *testing.T) {
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	migrations := repositoryMigrations(t)
	i := migrationIndex(t, migrations, "0036_gorgeous_cardiac")
	requireMigrationCount(t, conn, migrations[:i], i)
	ctx := context.Background()
	if _, err := conn.ExecContext(ctx, `INSERT INTO sessions(id,project_id,title,provider,model,reasoning_effort,status,created_at,updated_at,metadata_revision,history_generation)
 VALUES('legacy','project','Legacy','codex','selected-model','high','idle',1,1,7,1);
 INSERT INTO session_details(session_id,data) VALUES('legacy','{"provider":"codex","runtime_mode":"fullAccess","model":"selected-model","reasoning_effort":"high","service_tier":"fast","context_window":"long","auto_route":true,"history_generation":1}')`); err != nil {
		t.Fatal(err)
	}
	requireMigrationCount(t, conn, migrations[:i+1], 1)
	var raw []byte
	var generation, revision int
	if err := conn.QueryRowContext(ctx, "SELECT task_configuration,history_generation,metadata_revision FROM sessions WHERE id='legacy'").Scan(&raw, &generation, &revision); err != nil {
		t.Fatal(err)
	}
	if generation != 1 || revision != 7 {
		t.Fatalf("generation %d revision %d", generation, revision)
	}
	edit, err := DecodeTaskMetadataEdit(raw)
	if err != nil {
		t.Fatal(err)
	}
	restored, err := ApplyTaskMetadataEdit(sessionSaveFields(`{"provider":"claude"}`), edit)
	if err != nil {
		t.Fatal(err)
	}
	for k, v := range sessionSaveFields(`{"provider":"codex","runtime_mode":"fullAccess","model":"selected-model","reasoning_effort":"high","service_tier":"fast","context_window":"long","auto_route":true}`) {
		if string(restored[k]) != string(v) {
			t.Errorf("%s = %s, want %s", k, restored[k], v)
		}
	}
}

func TestLegacyEffortCanBeClearedWithoutRewritingDetail(t *testing.T) {
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	migrations := repositoryMigrations(t)
	i := migrationIndex(t, migrations, "0028_good_loners")
	requireMigrationCount(t, conn, migrations[:i], i)
	ctx := context.Background()
	const task = "00000000-0000-4000-8000-000000000002"
	const project = "00000000-0000-4000-8000-000000000001"
	const detail = `{"id":"` + task + `","project_id":"` + project + `","title":"Task","provider":"codex","runtime_mode":"ask","status":"working","created_at":1,"updated_at":1,"reasoning_effort":"max","messages":[],"turns":[{"id":"00000000-0000-4000-8000-000000000003","status":"running","turn_count":1,"started_at":1}]}`
	if _, err := conn.ExecContext(ctx, `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at) VALUES(?,?,'Task','codex','working',1,1)`, task, project); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, "INSERT INTO session_details(session_id,data) VALUES(?,?)", task, detail); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO messages(id,session_id,position,role,content,created_at,streaming) VALUES('00000000-0000-4000-8000-000000000004',?,0,'user','Preserve transcript',1,0)`, task); err != nil {
		t.Fatal(err)
	}
	requireMigrationCount(t, conn, migrations, len(migrations)-i)
	load := func() (*LiveSessions, sessionFields) {
		t.Helper()
		live, err := LoadLiveSessions(ctx, db)
		if err != nil {
			t.Fatal(err)
		}
		row, err := live.Get(task)
		if err != nil || row == nil || sessionDetailLoaded(row) {
			t.Fatalf("expected list row: %v", err)
		}
		return live, row
	}
	_, row := load()
	if metadataString(row, "reasoning_effort") != "max" {
		t.Fatal("effort was not backfilled")
	}
	delete(row, "reasoning_effort")
	columns, err := sessionColumnsForSave(row)
	if err != nil {
		t.Fatal(err)
	}
	batch, err := PrepareSessionColumnBatch([]SessionColumnWrite{{Columns: columns}}, false)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	ids, err := batch.Write(ctx, conn)
	if err != nil || len(ids) != 1 || ids[0] != task {
		t.Fatalf("list save %v: %v", ids, err)
	}
	if _, err := conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	var stored string
	if err := conn.QueryRowContext(ctx, "SELECT data FROM session_details WHERE session_id=?", task).Scan(&stored); err != nil || stored != detail {
		t.Fatalf("list edit rewrote detail: %v", err)
	}
	live, row := load()
	if saveNonNull(row["reasoning_effort"]) {
		t.Fatal("effort survived list edit")
	}
	hydrated, err := live.Hydrate(ctx, task)
	if err != nil || !sessionDetailLoaded(hydrated) || saveNonNull(hydrated["reasoning_effort"]) {
		t.Fatalf("effort after hydration %s: %v", hydrated["reasoning_effort"], err)
	}
}
