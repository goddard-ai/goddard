package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"testing"
)

func TestTranscriptWindowOmitsHeaderFromOldHistoryGeneration(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	cols := SessionColumns{ID: "00000000-0000-4000-8000-000000000001", ProjectID: "00000000-0000-4000-8000-000000000002", Title: "task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
	value, err := ProjectSession(cols)
	if err != nil {
		t.Fatal(err)
	}
	delete(value, "detail_loaded")
	value["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "hello", "created_at": 3, "streaming": false}}
	raw, _ := json.Marshal(value)
	var session map[string]json.RawMessage
	_ = json.Unmarshal(raw, &session)
	prepared, err := PrepareIndexedNewSessionWrite(cols, session)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = prepared.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "UPDATE sessions SET history_generation=1 WHERE id=?", cols.ID); err != nil {
		t.Fatal(err)
	}
	window, err := ReadTranscriptWindow(ctx, conn, TranscriptWindowRequest{SessionID: cols.ID, Target: TranscriptWindowTarget{Kind: "latest"}})
	if err != nil || window == nil || window.SessionHeader != nil || len(window.Entries) != 1 {
		t.Fatalf("stale header window: %+v %v", window, err)
	}
}
