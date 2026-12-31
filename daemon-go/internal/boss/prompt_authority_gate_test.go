//go:build unix

package boss

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestPromptAuthorityLeaseFencesMutationAndRefreshesEvidence(t *testing.T) {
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
	if _, err := db.Exec(string(schema)); err != nil {
		t.Fatal(err)
	}
	exec(t, db, `CREATE TABLE sessions(id TEXT PRIMARY KEY,project_id TEXT NOT NULL,boss_managed INTEGER NOT NULL,archived_at INTEGER)`)
	project := "10000000-0000-4000-8000-000000000001"
	current := "10000000-0000-4000-8000-000000000002"
	old := "10000000-0000-4000-8000-000000000003"
	target := "10000000-0000-4000-8000-000000000004"
	state := fmt.Sprintf(`{"identity":{"id":%q},"sessionId":%q,"employees":[]}`, project, current)
	if _, err := SaveSnapshot(ctx, db, nil, []byte(state)); err != nil {
		t.Fatal(err)
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if _, err := conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	defer conn.ExecContext(ctx, `ROLLBACK`)
	bossRoot := filepath.Join(root, "boss")
	if err := os.MkdirAll(bossRoot, 0700); err != nil {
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
	if _, err := gate.TryMutation(); !errors.Is(err, ErrPromptAuthorityBusy) {
		t.Fatalf("mutation crossed an authority lease: %v", err)
	}
	otherGate, err := NewPromptAuthorityGate(owner)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := otherGate.TryMutation(); !errors.Is(err, ErrPromptAuthorityBusy) {
		t.Fatalf("second gate crossed an authority lease: %v", err)
	}
	if err := owner.Close(); !errors.Is(err, storage.ErrDirectoryOwnerBusy) {
		t.Fatalf("directory lock closed during authority lease: %v", err)
	}
	autocommit, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := lease.ResolveRouteInTransaction(ctx, autocommit, old, target); err == nil {
		autocommit.Close()
		t.Fatal("authority accepted an autocommit connection")
	}
	autocommit.Close()
	foreignDB, err := sql.Open("sqlite3", filepath.Join(t.TempDir(), "app.db"))
	if err != nil {
		t.Fatal(err)
	}
	defer foreignDB.Close()
	foreign, err := foreignDB.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := foreign.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		foreign.Close()
		t.Fatal(err)
	}
	if _, err := lease.ResolveRouteInTransaction(ctx, foreign, old, target); err == nil {
		foreign.Close()
		t.Fatal("authority accepted a different database")
	}
	if err := lease.EnsureCoordinatorInTransaction(ctx, foreign, current); err == nil {
		foreign.Close()
		t.Fatal("coordinator authority accepted a different database")
	}
	_, _ = foreign.ExecContext(ctx, `ROLLBACK`)
	foreign.Close()
	memoryDB, err := sql.Open("sqlite3", ":memory:")
	if err != nil {
		t.Fatal(err)
	}
	defer memoryDB.Close()
	memory, err := memoryDB.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := memory.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		memory.Close()
		t.Fatal(err)
	}
	if _, err := lease.ResolveRouteInTransaction(ctx, memory, old, target); err == nil {
		memory.Close()
		t.Fatal("authority accepted an in-memory database")
	}
	_, _ = memory.ExecContext(ctx, `ROLLBACK`)
	memory.Close()
	if route, err := lease.ResolveRouteInTransaction(ctx, conn, old, target); err != nil || route.Kind != PromptRouteOrdinary {
		t.Fatalf("initial authority: %+v, %v", route, err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO sessions VALUES(?,?,0,NULL),(?,?,0,NULL),(?,?,0,NULL)`, old, project, target, project, current, project); err != nil {
		t.Fatal(err)
	}
	if err := lease.AuthorizeLocalPrompt(ctx, conn, old, target); err != nil {
		t.Fatal(err)
	}
	for _, pair := range [][2]string{{current, target}, {old, current}, {old, old}, {old, project}} {
		if err := lease.AuthorizeLocalPrompt(ctx, conn, pair[0], pair[1]); !errors.Is(err, storage.ErrAgentPromptDenied) {
			t.Fatalf("accepted restricted route %v: %v", pair, err)
		}
	}
	if _, err := conn.ExecContext(ctx, `UPDATE sessions SET boss_managed=1 WHERE id=?`, target); err != nil {
		t.Fatal(err)
	}
	if err := lease.AuthorizeLocalPrompt(ctx, conn, old, target); !errors.Is(err, storage.ErrAgentPromptDenied) {
		t.Fatalf("managed task admitted: %v", err)
	}
	if _, err := conn.ExecContext(ctx, `DELETE FROM sessions`); err != nil {
		t.Fatal(err)
	}
	lease.Close()
	lease.Close()
	if _, err := lease.ResolveRouteInTransaction(ctx, conn, old, target); err == nil {
		t.Fatal("closed lease remained usable")
	}
	release, err := gate.TryMutation()
	if err != nil {
		t.Fatal(err)
	}
	rotation := fmt.Sprintf(`{"intent":{"bossId":%q,"oldSessionId":%q,"oldGeneration":1,"newSessionId":%q,"createdAt":2}}`, project, old, current)
	if err := os.WriteFile(filepath.Join(bossRoot, "rotation.json"), []byte(rotation), 0600); err != nil {
		release()
		t.Fatal(err)
	}
	release()
	lease, err = gate.TryObserve()
	if err != nil {
		t.Fatal(err)
	}
	if _, err := lease.ResolveRouteInTransaction(ctx, conn, old, target); !errors.Is(err, ErrFencedBossPrompt) {
		lease.Close()
		t.Fatalf("new rotation evidence was not applied: %v", err)
	}
	lease.Close()
	release, err = gate.TryMutation()
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(bossRoot, "continuity.json"), []byte(`{"frozenCoordinator":{}}`), 0600); err != nil {
		release()
		t.Fatal(err)
	}
	release()
	if _, err := gate.TryObserve(); err == nil {
		t.Fatal("malformed continuity evidence was accepted")
	}
	release, err = gate.TryMutation()
	if err != nil {
		t.Fatalf("failed observation left gate held: %v", err)
	}
	release()
	if _, err := conn.ExecContext(ctx, `ROLLBACK`); err != nil {
		t.Fatal(err)
	}
	if err := conn.Close(); err != nil {
		t.Fatal(err)
	}
	if err := db.Close(); err != nil {
		t.Fatal(err)
	}
	if err := owner.Close(); err != nil {
		t.Fatal(err)
	}
	if _, err := gate.TryObserve(); err == nil {
		t.Fatal("closed data-directory owner permitted an authority lease")
	}
}
