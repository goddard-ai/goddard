package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"strings"
	"testing"
)

func TestDesktopQueuePersistsAndFencesConflictingEdits(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	columns := SessionColumns{ID: liveTestID, ProjectID: "00000000-0000-4000-8000-000000000002", Title: "task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
	row, err := ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(row, "detail_loaded")
	row["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "old", "created_at": 1, "streaming": false}}
	encoded, _ := json.Marshal(row)
	var fields sessionFields
	if err = json.Unmarshal(encoded, &fields); err != nil {
		t.Fatal(err)
	}
	write, err := PrepareIndexedNewSessionWrite(columns, fields)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = write.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	skeleton, _ := ProjectSession(columns)
	encoded, _ = json.Marshal(skeleton)
	fields = nil
	_ = json.Unmarshal(encoded, &fields)
	live := NewLiveSessions(db)
	if err = live.Put(fields); err != nil {
		t.Fatal(err)
	}
	id := "00000000-0000-4000-8000-000000000004"
	msg := json.RawMessage(`{"id":"` + id + `","content":"follow up","created_at":3}`)
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_queue BEFORE UPDATE ON transcript_heads BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if err = live.SetDesktopQueuedPrompt(ctx, columns.ID, id, msg); err == nil {
		t.Fatal("failed write was accepted")
	}
	failed, err := live.Get(columns.ID)
	if err != nil || strings.Contains(string(failed["queued_messages"]), id) {
		t.Fatalf("failed write was published: %s %v", failed["queued_messages"], err)
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_queue`); err != nil {
		t.Fatal(err)
	}
	if err = live.SetDesktopQueuedPrompt(ctx, columns.ID, id, msg); err != nil {
		t.Fatal(err)
	}
	if err = live.SetDesktopQueuedPrompt(ctx, columns.ID, id, msg); err != nil {
		t.Fatalf("retry: %v", err)
	}
	changed := json.RawMessage(`{"id":"` + id + `","content":"different","created_at":3}`)
	if err = live.SetDesktopQueuedPrompt(ctx, columns.ID, id, changed); err == nil {
		t.Fatal("accepted conflicting retry")
	}
	reloaded, _, err := LoadSessionForUpdate(ctx, conn, fields)
	if err != nil || !strings.Contains(string(reloaded["queued_messages"]), `"durable":true`) || !strings.Contains(string(reloaded["queued_messages"]), "follow up") {
		t.Fatalf("reload: %s %v", reloaded["queued_messages"], err)
	}
	if err = live.SetDesktopQueuedPrompt(ctx, columns.ID, id, nil); err != nil {
		t.Fatal(err)
	}
	reloaded, _, err = LoadSessionForUpdate(ctx, conn, fields)
	if err != nil || strings.Contains(string(reloaded["queued_messages"]), id) {
		t.Fatalf("delete: %s %v", reloaded["queued_messages"], err)
	}
}
