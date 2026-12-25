package boss

import (
	"context"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"testing"
)

func TestPromptCoordinatorAvailability(t *testing.T) {
	ctx := context.Background()
	db := testDB(t)
	exec(t, db, `CREATE TABLE sessions(id TEXT PRIMARY KEY,project_id TEXT NOT NULL,boss_managed INTEGER NOT NULL,archived_at INTEGER)`)
	project := "10000000-0000-4000-8000-000000000001"
	current := "10000000-0000-4000-8000-000000000002"
	other := "10000000-0000-4000-8000-000000000003"
	state := fmt.Sprintf(`{"identity":{"id":%q},"sessionId":%q,"employees":[]}`, project, current)
	if _, err := SaveSnapshot(ctx, db, nil, []byte(state)); err != nil {
		t.Fatal(err)
	}
	exec(t, db, `INSERT INTO sessions VALUES (?,?,1,NULL)`, current, project)
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	defer conn.ExecContext(ctx, `ROLLBACK`)
	dir := t.TempDir()
	path := filepath.Join(dir, "continuity.json")
	journal, err := LoadPromptRotationJournal(filepath.Join(dir, "rotation.json"))
	if err != nil {
		t.Fatal(err)
	}
	empty, err := LoadPromptContinuity(path)
	if err != nil || EnsurePromptCoordinatorAvailableInTransaction(ctx, conn, journal, empty, current) != nil {
		t.Fatalf("available coordinator rejected: %v", err)
	}
	history, err := os.ReadFile("../../testdata/boss_rotation.json")
	if err != nil {
		t.Fatal(err)
	}
	completed, err := parsePromptRotationJournal(history)
	if err != nil {
		t.Fatal(err)
	}
	if err := EnsurePromptCoordinatorAvailableInTransaction(ctx, conn, completed, empty, current); err != nil {
		t.Fatalf("completed rotation history blocked its current coordinator: %v", err)
	}
	if err := EnsurePromptCoordinatorAvailableInTransaction(ctx, conn, journal, nil, current); err == nil {
		t.Fatal("missing continuity evidence accepted")
	}
	if _, err = conn.ExecContext(ctx, `UPDATE sessions SET archived_at=1 WHERE id=?`, current); err != nil {
		t.Fatal(err)
	}
	if err := EnsurePromptCoordinatorAvailableInTransaction(ctx, conn, journal, empty, current); !errors.Is(err, ErrCoordinatorUnavailable) {
		t.Fatalf("archived coordinator accepted: %v", err)
	}
	if _, err = conn.ExecContext(ctx, `UPDATE sessions SET archived_at=NULL WHERE id=?`, current); err != nil {
		t.Fatal(err)
	}
	pending, err := parsePromptRotationJournal([]byte(fmt.Sprintf(`{"intent":{"bossId":%q,"oldSessionId":%q,"newSessionId":%q,"oldGeneration":0,"createdAt":1}}`, project, current, other)))
	if err != nil {
		t.Fatal(err)
	}
	if err := EnsurePromptCoordinatorAvailableInTransaction(ctx, conn, pending, empty, current); !errors.Is(err, ErrCoordinatorUnavailable) {
		t.Fatalf("pending coordinator accepted: %v", err)
	}
	if _, err := parsePromptRotationJournal([]byte(`{"generation":"invalid"}`)); err == nil {
		t.Fatal("unvalidated rotation journal accepted")
	}
	frozen := fmt.Sprintf(`{"frozenCoordinator":{"predecessor":%q,"successor":%q,"generation":0,"package":null}}`, current, other)
	if err = os.WriteFile(path, []byte(frozen), 0600); err != nil {
		t.Fatal(err)
	}
	continuity, err := LoadPromptContinuity(path)
	if err != nil {
		t.Fatal(err)
	}
	if err = EnsurePromptCoordinatorAvailableInTransaction(ctx, conn, journal, continuity, current); !errors.Is(err, ErrCoordinatorUnavailable) {
		t.Fatalf("frozen coordinator accepted: %v", err)
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO sessions VALUES (?,?,1,NULL)`, other, project); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `UPDATE boss_coordinator SET data=json_set(data,'$.sessionId',?)`, other); err != nil {
		t.Fatal(err)
	}
	if err = EnsurePromptCoordinatorAvailableInTransaction(ctx, conn, journal, continuity, other); !errors.Is(err, ErrCoordinatorUnavailable) {
		t.Fatalf("frozen successor accepted: %v", err)
	}
	for _, bad := range []string{
		`null`, `{"deliveries":null}`, `{"deliveries":[{}]}`,
		`{"rotationRequest":{"requestedAt":"bad","reason":"test"}}`,
		`{"frozenCoordinator":{},"frozenCoordinator":null}`,
		fmt.Sprintf(`{"frozenCoordinator":{"predecessor":%q,"predecessor":%q,"successor":%q,"generation":0}}`, current, other, other),
		fmt.Sprintf(`{"frozenCoordinator":{"Predecessor":%q,"successor":%q,"generation":0}}`, current, other),
	} {
		if err = os.WriteFile(path, []byte(bad), 0600); err != nil {
			t.Fatal(err)
		}
		if _, err = LoadPromptContinuity(path); err == nil {
			t.Fatalf("unvalidated ledger accepted: %s", bad)
		}
	}
	invalidIntent := fmt.Sprintf(`{"intent":{"bossId":%q,"OldSessionId":%q,"newSessionId":%q,"oldGeneration":0,"createdAt":1}}`, project, current, other)
	if _, err = parsePromptRotationJournal([]byte(invalidIntent)); err == nil {
		t.Fatal("rotation intent accepted a case-altered identity field")
	}
}
