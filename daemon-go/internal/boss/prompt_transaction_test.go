//go:build unix

package boss

import (
	"context"
	"database/sql"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestBossSnapshotAndReceiptShareOwnedTransaction(t *testing.T) {
	ctx := context.Background()
	root := t.TempDir()
	owner, err := storage.OpenDataDirectoryOwner(root, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer owner.Close()
	db, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	schema, err := os.ReadFile("../../../db/migrations/0033_clever_nitro.sql")
	if err != nil {
		t.Fatal(err)
	}
	if _, err = db.Exec(string(schema)); err != nil {
		t.Fatal(err)
	}
	exec(t, db, `CREATE TABLE prompt_receipts(id TEXT PRIMARY KEY)`)
	initial := []byte(`{"employees":[{"sessionId":"one","ticket":{"pendingPrompts":[]}}]}`)
	revision, err := SaveSnapshot(ctx, db, nil, initial)
	if err != nil {
		t.Fatal(err)
	}
	gate, err := NewPromptAuthorityGate(owner)
	if err != nil {
		t.Fatal(err)
	}
	lease, err := gate.TryObserve()
	if err != nil {
		t.Fatal(err)
	}
	defer lease.Close()
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, `PRAGMA synchronous=NORMAL`); err != nil {
		t.Fatal(err)
	}
	next := []byte(`{"employees":[{"sessionId":"one","ticket":{"pendingPrompts":["follow-up"]}}]}`)
	if _, err = lease.SaveSnapshotInTransaction(ctx, conn, &revision, next); err == nil {
		t.Fatal("autocommit snapshot write was accepted")
	}
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	if _, err = lease.SaveSnapshotInTransaction(ctx, conn, &revision, next); err == nil {
		t.Fatal("snapshot write accepted weaker-than-FULL durability")
	}
	if _, err = conn.ExecContext(ctx, `ROLLBACK`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `PRAGMA synchronous=FULL`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO prompt_receipts VALUES ('request')`); err != nil {
		t.Fatal(err)
	}
	newRevision, err := lease.SaveSnapshotInTransaction(ctx, conn, &revision, next)
	if err != nil || newRevision != revision+1 {
		t.Fatalf("transactional write: revision %d, %v", newRevision, err)
	}
	if _, err = conn.ExecContext(ctx, `ROLLBACK`); err != nil {
		t.Fatal(err)
	}
	var count int
	if err = db.QueryRowContext(ctx, `SELECT count(*) FROM prompt_receipts`).Scan(&count); err != nil || count != 0 {
		t.Fatalf("receipt survived rollback: %d, %v", count, err)
	}
	after, loaded, err := ReadSnapshot(ctx, db)
	if err != nil || loaded != revision || strings.Contains(string(after), "follow-up") {
		t.Fatalf("Boss update survived rollback: %s revision %d, %v", after, loaded, err)
	}
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	stale := revision - 1
	if _, err = lease.SaveSnapshotInTransaction(ctx, conn, &stale, next); !errors.Is(err, ErrRevisionConflict) {
		t.Fatalf("stale Boss revision was accepted: %v", err)
	}
	if _, err = conn.ExecContext(ctx, `ROLLBACK`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER fail_boss_update BEFORE UPDATE ON boss_records BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO prompt_receipts VALUES ('request')`); err != nil {
		t.Fatal(err)
	}
	if _, err = lease.SaveSnapshotInTransaction(ctx, conn, &revision, next); err == nil {
		t.Fatal("injected Boss write failure was ignored")
	}
	if _, err = conn.ExecContext(ctx, `ROLLBACK`); err != nil {
		t.Fatal(err)
	}
	if err = db.QueryRowContext(ctx, `SELECT count(*) FROM prompt_receipts`).Scan(&count); err != nil || count != 0 {
		t.Fatalf("receipt survived failed Boss write: %d, %v", count, err)
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER fail_boss_update`); err != nil {
		t.Fatal(err)
	}
	for _, trigger := range []string{
		`CREATE TRIGGER unexpected_boss_effect AFTER UPDATE ON boss_records BEGIN INSERT INTO prompt_receipts VALUES ('trigger'); END`,
		`CREATE TRIGGER unexpected_boss_effect BEFORE UPDATE ON boss_records BEGIN SELECT RAISE(IGNORE); END`,
	} {
		if _, err = conn.ExecContext(ctx, trigger); err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(ctx, `INSERT INTO prompt_receipts VALUES ('request')`); err != nil {
			t.Fatal(err)
		}
		if _, err = lease.SaveSnapshotInTransaction(ctx, conn, &revision, next); err == nil {
			t.Fatalf("unexpected trigger effects accepted: %s", trigger)
		}
		if _, err = conn.ExecContext(ctx, `ROLLBACK`); err != nil {
			t.Fatal(err)
		}
		if err = db.QueryRowContext(ctx, `SELECT count(*) FROM prompt_receipts`).Scan(&count); err != nil || count != 0 {
			t.Fatalf("receipt or trigger effect survived rollback: %d, %v", count, err)
		}
		after, loaded, err = ReadSnapshot(ctx, db)
		if err != nil || loaded != revision || strings.Contains(string(after), "follow-up") {
			t.Fatalf("Boss update survived rejected trigger: %s revision %d, %v", after, loaded, err)
		}
		if _, err = conn.ExecContext(ctx, `DROP TRIGGER unexpected_boss_effect`); err != nil {
			t.Fatal(err)
		}
	}
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO prompt_receipts VALUES ('request')`); err != nil {
		t.Fatal(err)
	}
	if _, err = lease.SaveSnapshotInTransaction(ctx, conn, &revision, next); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `COMMIT`); err != nil {
		t.Fatal(err)
	}
	after, loaded, err = ReadSnapshot(ctx, db)
	if err != nil || loaded != revision+1 || !strings.Contains(string(after), "follow-up") {
		t.Fatalf("Boss update not committed: %s revision %d, %v", after, loaded, err)
	}
	if err = db.QueryRowContext(ctx, `SELECT count(*) FROM prompt_receipts`).Scan(&count); err != nil || count != 1 {
		t.Fatalf("receipt not committed: %d, %v", count, err)
	}
}
