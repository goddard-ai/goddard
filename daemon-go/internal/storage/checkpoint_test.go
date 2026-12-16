package storage

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"strings"
	"testing"
)

func TestCheckpointWriteFencesHistoryAndPreservesTerminalResult(t *testing.T) {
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
	value["turns"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000004", "turn_count": 1, "status": "completed", "started_at": 1, "completed_at": 2}}
	value["future_field"] = map[string]any{"keep": true}
	b, _ := json.Marshal(value)
	var fields map[string]json.RawMessage
	_ = json.Unmarshal(b, &fields)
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
	identity := TurnCheckpointIdentity{TurnID: "00000000-0000-4000-8000-000000000004"}
	cp := json.RawMessage(`{"turn_count":1,"git_ref":"refs/waku/first","status":"ready","files":[],"additions":0,"deletions":0,"created_at":2}`)
	if got, err := LoadTurnCheckpoint(ctx, conn, columns.ID, 1); err != nil || got != nil {
		t.Fatalf("empty checkpoint: %s %v", got, err)
	}
	if _, err = SaveTurnCheckpoint(ctx, conn, columns.ID, 1, TurnCheckpointIdentity{TurnID: identity.TurnID, HistoryGeneration: 1}, cp); !errors.Is(err, ErrObsoleteCheckpoint) {
		t.Fatalf("old generation: %v", err)
	}
	if _, err = SaveTurnCheckpoint(ctx, conn, columns.ID, 1, TurnCheckpointIdentity{TurnID: columns.ProjectID}, cp); !errors.Is(err, ErrObsoleteCheckpoint) {
		t.Fatalf("replaced turn: %v", err)
	}
	if _, err = SaveTurnCheckpoint(ctx, conn, columns.ID, 2, identity, cp); err == nil {
		t.Fatal("accepted mismatched checkpoint key")
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_checkpoint BEFORE UPDATE ON session_details BEGIN SELECT RAISE(ABORT,'injected failure'); END`); err != nil {
		t.Fatal(err)
	}
	if _, err = SaveTurnCheckpoint(ctx, conn, columns.ID, 1, identity, cp); err == nil {
		t.Fatal("expected checkpoint write failure")
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_checkpoint`); err != nil {
		t.Fatal(err)
	}
	var before string
	if err = conn.QueryRowContext(ctx, "SELECT data FROM session_details WHERE session_id=?", columns.ID).Scan(&before); err != nil || strings.Contains(before, "refs/waku/first") {
		t.Fatalf("failed write changed detail: %s %v", before, err)
	}
	result, err := SaveTurnCheckpoint(ctx, conn, columns.ID, 1, identity, cp)
	if err != nil || !strings.Contains(string(result), "refs/waku/first") {
		t.Fatalf("save: %s %v", result, err)
	}
	if got, err := LoadTurnCheckpoint(ctx, conn, columns.ID, 1); err != nil || !strings.Contains(string(got), "refs/waku/first") {
		t.Fatalf("load: %s %v", got, err)
	}
	if got, err := LoadTurnCheckpoint(ctx, conn, columns.ID, 2); err != nil || got != nil {
		t.Fatalf("missing turn: %s %v", got, err)
	}
	later := json.RawMessage(`{"turn_count":1,"git_ref":"refs/waku/later","status":"ready","files":[],"created_at":3}`)
	result, err = SaveTurnCheckpoint(ctx, conn, columns.ID, 1, identity, later)
	if err != nil || !strings.Contains(string(result), "refs/waku/first") {
		t.Fatalf("terminal overwritten: %s %v", result, err)
	}
	var data string
	if err = conn.QueryRowContext(ctx, "SELECT data FROM session_details WHERE session_id=?", columns.ID).Scan(&data); err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(data, "future_field") || !strings.Contains(data, "refs/waku/first") {
		t.Fatalf("lost persisted data: %s", data)
	}
	if _, err = conn.ExecContext(ctx, "DELETE FROM sessions WHERE id=?", columns.ID); err != nil {
		t.Fatal(err)
	}
	result, err = SaveTurnCheckpoint(ctx, conn, columns.ID, 1, identity, cp)
	if err != nil || result != nil {
		t.Fatalf("deleted session recreated: %s %v", result, err)
	}
	if got, err := LoadTurnCheckpoint(ctx, conn, columns.ID, 1); err != nil || got != nil {
		t.Fatalf("deleted session checkpoint: %s %v", got, err)
	}
}
