package boss

import (
	"context"
	"database/sql"
	"errors"
	"os"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestSharedSessionAndBossCommit(t *testing.T) {
	ctx := context.Background()
	db := testDB(t)
	db.SetMaxOpenConns(1)
	migrations, err := storage.LoadMigrations(os.DirFS("../../.."), "db/migrations")
	if err != nil {
		t.Fatal(err)
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = storage.ApplyMigrations(ctx, conn, migrations); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "PRAGMA synchronous=NORMAL"); err != nil {
		t.Fatal(err)
	}
	conn.Close()
	initial := []byte(`{"sessionId":null,"employees":[]}`)
	revision, err := SaveSnapshot(ctx, db, nil, initial)
	if err != nil {
		t.Fatal(err)
	}
	updated := []byte(`{"sessionId":"00000000-0000-4000-8000-000000000001","employees":[]}`)
	id := "00000000-0000-4000-8000-000000000001"
	batch, err := storage.PrepareSessionColumnBatch([]storage.SessionColumnWrite{{Columns: storage.SessionColumns{ID: id, ProjectID: "00000000-0000-4000-8000-000000000002", Title: "Boss", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 1, BossManaged: true}}}, true)
	if err != nil {
		t.Fatal(err)
	}
	calls := 0
	session := func(ctx context.Context, conn *sql.Conn) error {
		calls++
		var sync int
		if err := conn.QueryRowContext(ctx, "PRAGMA synchronous").Scan(&sync); err != nil {
			return err
		}
		if sync != 2 {
			t.Errorf("shared commit synchronous = %d, want FULL", sync)
		}
		_, err := batch.Write(ctx, conn)
		return err
	}
	assertUnchanged := func() {
		t.Helper()
		var count, sync int
		if err := db.QueryRowContext(ctx, "SELECT count(*) FROM sessions WHERE id=?", id).Scan(&count); err != nil || count != 0 {
			t.Fatalf("session survived failed commit: %d %v", count, err)
		}
		raw, current, err := ReadSnapshot(ctx, db)
		if err != nil || current != revision || !sameJSON(string(raw), string(initial)) {
			t.Fatalf("Boss changed after failure: %s rev %d %v", raw, current, err)
		}
		if err := db.QueryRowContext(ctx, "PRAGMA synchronous").Scan(&sync); err != nil || sync != 1 {
			t.Fatalf("synchronous was not restored: %d %v", sync, err)
		}
	}
	for _, trigger := range []string{
		`CREATE TRIGGER reject_joint BEFORE INSERT ON sessions BEGIN SELECT RAISE(ABORT,'session failure'); END`,
		`CREATE TRIGGER reject_joint BEFORE UPDATE ON boss_coordinator BEGIN SELECT RAISE(ABORT,'boss failure'); END`,
	} {
		exec(t, db, trigger)
		if _, err := SaveSnapshotWithSession(ctx, db, &revision, updated, session); err == nil {
			t.Fatal("expected joint commit to fail")
		}
		exec(t, db, "DROP TRIGGER reject_joint")
		assertUnchanged()
	}
	before := calls
	current, err := SaveSnapshotWithSession(ctx, db, &revision, updated, session)
	if err != nil || current != revision+1 || calls != before+1 {
		t.Fatalf("joint commit: revision %d calls %d %v", current, calls, err)
	}
	var stored string
	if err := db.QueryRowContext(ctx, "SELECT title FROM sessions WHERE id=?", id).Scan(&stored); err != nil || stored != "Boss" {
		t.Fatalf("session missing after commit: %q %v", stored, err)
	}
	var sync int
	if err := db.QueryRowContext(ctx, "PRAGMA synchronous").Scan(&sync); err != nil || sync != 1 {
		t.Fatalf("synchronous after success: %d %v", sync, err)
	}
	before = calls
	if _, err := SaveSnapshotWithSession(ctx, db, &revision, updated, session); !errors.Is(err, ErrRevisionConflict) || calls != before {
		t.Fatalf("stale write executed session: %v calls=%d", err, calls)
	}
	writeOnlySession := func(ctx context.Context, conn *sql.Conn) error {
		calls++
		_, err := conn.ExecContext(ctx, "UPDATE sessions SET title='renamed' WHERE id=?", id)
		return err
	}
	next, err := SaveSnapshotWithSession(ctx, db, &current, updated, writeOnlySession)
	if err != nil || next != current || calls != before+1 {
		t.Fatalf("unchanged Boss commit: %d %v calls %d", next, err, calls)
	}
	if err := db.QueryRowContext(ctx, "SELECT title FROM sessions WHERE id=?", id).Scan(&stored); err != nil || stored != "renamed" {
		t.Fatalf("session-only update missing: %q %v", stored, err)
	}
}
