package storage

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"strings"
	"testing"
)

func TestExistingSessionWriteFencesConflictsAndPreservesCheckpoints(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	columns := SessionColumns{ID: "00000000-0000-4000-8000-000000000001", ProjectID: "00000000-0000-4000-8000-000000000002", Title: "task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
	value, err := ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(value, "detail_loaded")
	value["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "initial", "created_at": 3, "streaming": false}}
	value["turns"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000004", "turn_count": 1, "status": "completed", "provider_turn_started": true, "started_at": 1, "completed_at": 2, "checkpoint": map[string]any{"turn_count": 1, "git_ref": "refs/waku/durable", "status": "ready", "files": []any{}, "additions": 0, "deletions": 0, "created_at": 2}}}
	encoded, _ := json.Marshal(value)
	var fields map[string]json.RawMessage
	if err = json.Unmarshal(encoded, &fields); err != nil {
		t.Fatal(err)
	}
	create, err := PrepareIndexedNewSessionWrite(columns, fields)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = create.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	skeletonValue, _ := ProjectSession(columns)
	skeletonJSON, _ := json.Marshal(skeletonValue)
	var skeleton map[string]json.RawMessage
	_ = json.Unmarshal(skeletonJSON, &skeleton)
	hydrated, base, err := LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil {
		t.Fatal(err)
	}
	stale, staleBase, err := LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil {
		t.Fatal(err)
	}
	hydrated["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000003","role":"user","content":"updated","created_at":3,"streaming":false}]`)
	hydrated["turns"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000004","turn_count":1,"status":"completed","provider_turn_started":true,"started_at":1,"completed_at":2,"checkpoint":null}]`)
	update, err := PrepareExistingSessionWrite(columns, hydrated, base)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(update.Session()["turns"]), "refs/waku/durable") {
		t.Fatal("candidate dropped terminal checkpoint")
	}
	old, err := PrepareExistingSessionWrite(columns, stale, staleBase)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = update.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = old.Write(ctx, conn); !errors.Is(err, ErrSessionWriteConflict) {
		t.Fatalf("stale write: %v", err)
	}
	if _, err = conn.ExecContext(ctx, "ROLLBACK"); err != nil {
		t.Fatal(err)
	}
	got, _, err := LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(got["messages"]), "updated") || !strings.Contains(string(got["turns"]), "refs/waku/durable") {
		t.Fatalf("lost content or checkpoint: %s %s", got["messages"], got["turns"])
	}
	var rev int
	if err = conn.QueryRowContext(ctx, "SELECT revision FROM transcript_heads WHERE session_id=?", columns.ID).Scan(&rev); err != nil || rev != 2 {
		t.Fatalf("index revision %d: %v", rev, err)
	}
	// A failure after detail/messages have changed must roll back all rows.
	fresh, latestBase, err := LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil {
		t.Fatal(err)
	}
	fresh["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000003","role":"user","content":"failed update","created_at":3,"streaming":false}]`)
	failed, err := PrepareExistingSessionWrite(columns, fresh, latestBase)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_update BEFORE UPDATE ON transcript_heads BEGIN SELECT RAISE(ABORT,'index failure'); END`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = failed.Write(ctx, conn); err == nil {
		t.Fatal("expected index write failure")
	}
	if _, err = conn.ExecContext(ctx, "ROLLBACK"); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "DROP TRIGGER reject_update"); err != nil {
		t.Fatal(err)
	}
	got, _, err = LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil || !strings.Contains(string(got["messages"]), "updated") {
		t.Fatalf("failed write changed message: %s %v", got["messages"], err)
	}
	// The same prepared candidate is retryable because the failed transaction
	// did not advance the baseline or publish any partial state.
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = failed.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}

	latest, indexBase, err := LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil {
		t.Fatal(err)
	}
	indexCandidate, err := PrepareExistingSessionWrite(columns, latest, indexBase)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `UPDATE transcript_entries SET fingerprint=fingerprint+1 WHERE session_id=?`, columns.ID); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = indexCandidate.Write(ctx, conn); !errors.Is(err, ErrSessionWriteConflict) {
		t.Fatalf("index-only mutation was not fenced: %v", err)
	}
	if _, err = conn.ExecContext(ctx, "ROLLBACK"); err != nil {
		t.Fatal(err)
	}

}
