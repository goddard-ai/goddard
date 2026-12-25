package storage

import (
	"bufio"
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"testing/fstest"
	"time"

	_ "github.com/mattn/go-sqlite3"
)

func repositoryMigrations(t *testing.T) []Migration {
	t.Helper()
	m, err := LoadMigrations(os.DirFS("../../../db"), "migrations")
	if err != nil {
		t.Fatal(err)
	}
	return m
}
func sqliteConn(t *testing.T, path string) (*sql.DB, *sql.Conn) {
	t.Helper()
	db, err := sql.Open("sqlite3", path+"?_busy_timeout=5000&_journal_mode=WAL")
	if err != nil {
		t.Fatal(err)
	}
	conn, err := db.Conn(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close(); db.Close() })
	return db, conn
}
func TestMigrationSequenceValidation(t *testing.T) {
	for _, tree := range []fstest.MapFS{{"0001_missing.sql": &fstest.MapFile{Data: []byte("SELECT 1")}}, {"0000_empty.sql": &fstest.MapFile{Data: []byte("  ")}}, {"bad.sql": &fstest.MapFile{Data: []byte("SELECT 1")}}} {
		if _, err := LoadMigrations(tree, "."); err == nil {
			t.Fatal("accepted invalid migration sequence")
		}
	}
}
func TestMigrationsApplyOnceAndRollback(t *testing.T) {
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "test.db"))
	ctx := context.Background()
	m := repositoryMigrations(t)
	requireMigrationCount(t, conn, m, len(m))
	rows, err := conn.QueryContext(ctx, "SELECT tag FROM migrations ORDER BY tag")
	if err != nil {
		t.Fatal(err)
	}
	defer rows.Close()
	for _, migration := range m {
		if !rows.Next() {
			t.Fatalf("missing migration %q: %v", migration.Tag, rows.Err())
		}
		var tag string
		if err := rows.Scan(&tag); err != nil || tag != migration.Tag {
			t.Fatalf("recorded %q, want %q: %v", tag, migration.Tag, err)
		}
	}
	if rows.Next() || rows.Err() != nil {
		t.Fatalf("unexpected migration or read error: %v", rows.Err())
	}
	requireMigrationCount(t, conn, m, 0)
	broken := []Migration{{Tag: "test_broken", SQL: "CREATE TABLE migration_should_rollback (id INTEGER); INVALID SQL;"}}
	if _, err = ApplyMigrations(ctx, conn, broken); err == nil {
		t.Fatal("broken migration succeeded")
	}
	var countTables int
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM sqlite_master WHERE name='migration_should_rollback'`).Scan(&countTables); err != nil || countTables != 0 {
		t.Fatalf("partial migration persisted: %d %v", countTables, err)
	}
}
func TestConcurrentMigrations(t *testing.T) {
	path := filepath.Join(t.TempDir(), "test.db")
	_, a := sqliteConn(t, path)
	_, b := sqliteConn(t, path)
	m := repositoryMigrations(t)
	var wg sync.WaitGroup
	var first, second int
	var errA, errB error
	start := make(chan struct{})
	wg.Add(2)
	go func() { defer wg.Done(); <-start; first, errA = ApplyMigrations(context.Background(), a, m) }()
	go func() { defer wg.Done(); <-start; second, errB = ApplyMigrations(context.Background(), b, m) }()
	close(start)
	wg.Wait()
	if errA != nil || errB != nil || first+second != len(m) {
		t.Fatalf("applied %d+%d, errors %v %v", first, second, errA, errB)
	}
	requireMigrationCount(t, a, m, 0)
}

func TestRecordedMigrationsSkipMissingSchema(t *testing.T) {
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "test.db"))
	ctx := context.Background()
	m := repositoryMigrations(t)
	requireMigrationCount(t, conn, nil, 0)
	for _, migration := range m {
		if _, err := conn.ExecContext(ctx, "INSERT INTO migrations(tag, applied_at) VALUES (?, 0)", migration.Tag); err != nil {
			t.Fatal(err)
		}
	}
	requireMigrationCount(t, conn, m, 0)
	var tables int
	if err := conn.QueryRowContext(ctx, "SELECT count(*) FROM sqlite_master WHERE name='sessions'").Scan(&tables); err != nil || tables != 0 {
		t.Fatalf("sessions table count %d: %v", tables, err)
	}
}

func TestMissingInitialMigrationRecordNamesFailedReplay(t *testing.T) {
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "test.db"))
	ctx := context.Background()
	m := repositoryMigrations(t)
	requireMigrationCount(t, conn, m, len(m))
	// The initial CREATE TABLE statements cannot replay over the existing schema.
	if _, err := conn.ExecContext(ctx, "DELETE FROM migrations WHERE tag=?", m[0].Tag); err != nil {
		t.Fatal(err)
	}
	if _, err := ApplyMigrations(ctx, conn, m); err == nil || !strings.Contains(err.Error(), m[0].Tag) {
		t.Fatalf("expected replay failure naming %q, got %v", m[0].Tag, err)
	}
}

func TestGoMigratedDatabaseOpensInRustDaemon(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon executable")
	}
	root := t.TempDir()
	db, conn := sqliteConn(t, filepath.Join(root, "app.db"))
	m := repositoryMigrations(t)
	if _, err := ApplyMigrations(context.Background(), conn, m); err != nil {
		t.Fatal(err)
	}
	conn.Close()
	db.Close()
	cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
	cmd.Env = []string{"HOME=" + root, "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=migration-test-token", "PATH=" + os.Getenv("PATH")}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() { _ = cmd.Process.Kill(); _ = cmd.Wait() }()
	ready := make(chan error, 1)
	go func() {
		var value struct {
			Address string `json:"address"`
		}
		err := json.NewDecoder(bufio.NewReader(stdout)).Decode(&value)
		if err == nil && value.Address == "" {
			err = fmt.Errorf("missing readiness address")
		}
		ready <- err
	}()
	select {
	case err := <-ready:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(15 * time.Second):
		t.Fatal("Rust daemon did not open Go-migrated database")
	}
}

func TestRustMigratedDatabaseNeedsNoGoMigrations(t *testing.T) {
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon executable")
	}
	root := t.TempDir()
	cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
	cmd.Env = []string{"HOME=" + root, "GODDARD_DATA_DIR=" + root, "GODDARD_DEV_DATA_DIR=" + root, "GODDARD_DAEMON_TOKEN=migration-test-token", "PATH=" + os.Getenv("PATH")}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() {
		if cmd.ProcessState == nil {
			_ = cmd.Process.Kill()
			_ = cmd.Wait()
		}
	}()
	ready := make(chan error, 1)
	go func() {
		var value struct {
			Address string `json:"address"`
		}
		err := json.NewDecoder(bufio.NewReader(stdout)).Decode(&value)
		if err == nil && value.Address == "" {
			err = fmt.Errorf("missing readiness address")
		}
		ready <- err
	}()
	select {
	case err := <-ready:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(15 * time.Second):
		t.Fatal("Rust daemon did not initialize database")
	}
	if err := cmd.Process.Kill(); err != nil {
		t.Fatal(err)
	}
	_ = cmd.Wait()
	_, conn := sqliteConn(t, filepath.Join(root, "app.db"))
	count, err := ApplyMigrations(context.Background(), conn, repositoryMigrations(t))
	if err != nil || count != 0 {
		t.Fatalf("Go reapplied %d migrations to Rust database: %v", count, err)
	}
}

func TestMigrationsPreserveExistingProject(t *testing.T) {
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "test.db"))
	ctx := context.Background()
	m := repositoryMigrations(t)
	if count, err := ApplyMigrations(ctx, conn, m[:1]); err != nil || count != 1 {
		t.Fatalf("initial migration %d %v", count, err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO projects(id,name,path,position,created_at) VALUES('fixture-id','Example','/fixture',0,42)`); err != nil {
		t.Fatal(err)
	}
	if count, err := ApplyMigrations(ctx, conn, m); err != nil || count != len(m)-1 {
		t.Fatalf("upgrade %d %v", count, err)
	}
	var name, path string
	var created int64
	if err := conn.QueryRowContext(ctx, `SELECT name,path,created_at FROM projects WHERE id='fixture-id'`).Scan(&name, &path, &created); err != nil || name != "Example" || path != "/fixture" || created != 42 {
		t.Fatalf("project changed: %s %s %d %v", name, path, created, err)
	}
}

func TestMigrationsRejectUnknownHistoryBeforeApplyingSQL(t *testing.T) {
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	ctx := context.Background()
	if _, err := conn.ExecContext(ctx, `CREATE TABLE migrations (tag TEXT PRIMARY KEY, applied_at INTEGER NOT NULL);
		INSERT INTO migrations VALUES ('9999_future', 0)`); err != nil {
		t.Fatal(err)
	}
	count, err := ApplyMigrations(ctx, conn, repositoryMigrations(t))
	if count != 0 || err == nil || !strings.Contains(err.Error(), "9999_future") {
		t.Fatalf("applied=%d, error=%v", count, err)
	}
	var tables int
	if err := conn.QueryRowContext(ctx, `SELECT count(*) FROM sqlite_master WHERE type='table' AND name!='migrations'`).Scan(&tables); err != nil || tables != 0 {
		t.Fatalf("unexpected schema changes: tables=%d, error=%v", tables, err)
	}
}
