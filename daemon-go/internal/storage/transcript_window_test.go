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

func TestTranscriptWindowKnownRevisionKeepsCursorAndOmitsEntries(t *testing.T) {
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
	value["runtime_event_cursor"] = map[string]any{"runtime_id": "00000000-0000-4000-8000-000000000004", "epoch": "00000000-0000-4000-8000-000000000005", "sequence": 5}
	raw, err := json.Marshal(value)
	if err != nil {
		t.Fatal(err)
	}
	var session map[string]json.RawMessage
	if err := json.Unmarshal(raw, &session); err != nil {
		t.Fatal(err)
	}
	prepared, err := PrepareIndexedNewSessionWrite(cols, session)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err := prepared.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	req := TranscriptWindowRequest{SessionID: cols.ID, Target: TranscriptWindowTarget{Kind: "latest"}}
	full, err := ReadTranscriptWindow(ctx, conn, req)
	if err != nil || full == nil || full.Unchanged || len(full.Entries) != 1 {
		t.Fatalf("initial window: %+v %v", full, err)
	}
	entryID := "00000000-0000-4000-8000-000000000003"
	limit := uint32(1)
	byteLimit := uint32(4096)
	around, err := ReadTranscriptWindow(ctx, conn, TranscriptWindowRequest{SessionID: cols.ID, Target: TranscriptWindowTarget{Kind: "around", EntryID: &entryID}, MaxEntries: &limit, MaxBytes: &byteLimit, DeferNavigation: true})
	if err != nil || around == nil || around.InvalidCursor || len(around.Entries) != 1 || around.Entries[0].Data.Message["id"] != entryID {
		t.Fatalf("single-entry around window: %+v %v", around, err)
	}
	req.KnownRevision = &full.Revision
	unchanged, err := ReadTranscriptWindow(ctx, conn, req)
	if err != nil || unchanged == nil || !unchanged.Unchanged || len(unchanged.Entries) != 0 || unchanged.MessageCount != full.MessageCount {
		t.Fatalf("conditional window: %+v %v", unchanged, err)
	}
	var cursor struct {
		RuntimeID string `json:"runtime_id"`
		Epoch     string `json:"epoch"`
		Sequence  uint64 `json:"sequence"`
	}
	if err := json.Unmarshal(unchanged.EventCursor, &cursor); err != nil {
		t.Fatalf("conditional cursor: %v", err)
	}
	if cursor.RuntimeID != "00000000-0000-4000-8000-000000000004" || cursor.Epoch != "00000000-0000-4000-8000-000000000005" || cursor.Sequence != 5 {
		t.Fatalf("conditional cursor: %+v", cursor)
	}
	wire, err := json.Marshal(unchanged)
	if err != nil {
		t.Fatal(err)
	}
	var payload map[string]json.RawMessage
	if err := json.Unmarshal(wire, &payload); err != nil {
		t.Fatal(err)
	}
	var wireCursor map[string]json.RawMessage
	if err := json.Unmarshal(payload["eventCursor"], &wireCursor); err != nil {
		t.Fatalf("eventCursor wire field: %v", err)
	}
	if len(wireCursor) != 3 || string(wireCursor["runtime_id"]) != `"00000000-0000-4000-8000-000000000004"` || string(wireCursor["epoch"]) != `"00000000-0000-4000-8000-000000000005"` || string(wireCursor["sequence"]) != "5" {
		t.Fatalf("eventCursor wire fields: %s", payload["eventCursor"])
	}
}
