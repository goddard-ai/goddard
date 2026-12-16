package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"strings"
	"testing"
)

func TestStableCheckpointRollsBackAndFencesReplacement(t *testing.T) {
	ctx := context.Background()
	_, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	columns := SessionColumns{ID: "00000000-0000-4000-8000-000000000001", ProjectID: "00000000-0000-4000-8000-000000000002", Title: "task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
	value, err := ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(value, "detail_loaded")
	value["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "before", "created_at": 3, "streaming": false}}
	encoded, _ := json.Marshal(value)
	var fields map[string]json.RawMessage
	if err := json.Unmarshal(encoded, &fields); err != nil {
		t.Fatal(err)
	}
	initial, err := PrepareIndexedNewSessionWrite(columns, fields)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = initial.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	skeletonValue, _ := ProjectSession(columns)
	skeletonJSON, _ := json.Marshal(skeletonValue)
	var skeleton map[string]json.RawMessage
	_ = json.Unmarshal(skeletonJSON, &skeleton)
	session, base, err := LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil {
		t.Fatal(err)
	}
	session["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000003","role":"user","content":"after","created_at":3,"streaming":false}]`)
	update, err := PrepareExistingSessionWrite(columns, session, base)
	if err != nil {
		t.Fatal(err)
	}
	link := StableLink{SessionID: columns.ID, Namespace: "test", RuntimeSessionID: "00000000-0000-4000-8000-000000000004", RuntimeInstance: "00000000-0000-4000-8000-000000000005", Generation: 1, Status: "live", UpdatedAt: 1}
	if err = SaveStableLink(ctx, conn, link); err != nil {
		t.Fatal(err)
	}
	applying, err := BeginStableCheckpoint(ctx, conn, link)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_checkpoint BEFORE UPDATE ON stable_runtime_links WHEN NEW.applied_seq > OLD.applied_seq BEGIN SELECT RAISE(ABORT,'injected checkpoint failure'); END`); err != nil {
		t.Fatal(err)
	}
	if err = CommitStableCheckpoint(ctx, conn, applying, 3, update); err == nil {
		t.Fatal("checkpoint unexpectedly succeeded")
	}
	stored, err := LoadStableLink(ctx, conn, link.SessionID)
	if err != nil || stored == nil || *stored != applying {
		t.Fatalf("failed checkpoint changed owner: %+v %v", stored, err)
	}
	got, _, err := LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil || !strings.Contains(string(got["messages"]), "before") {
		t.Fatalf("failed checkpoint changed transcript: %s %v", got["messages"], err)
	}
	if _, err = conn.ExecContext(ctx, "DROP TRIGGER reject_checkpoint"); err != nil {
		t.Fatal(err)
	}
	if err = CommitStableCheckpoint(ctx, conn, applying, 3, update); err != nil {
		t.Fatal(err)
	}
	stored, err = LoadStableLink(ctx, conn, link.SessionID)
	if err != nil || stored == nil || stored.Status != "live" || stored.AppliedSeq != 3 {
		t.Fatalf("committed cursor: %+v %v", stored, err)
	}
	got, freshBase, err := LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil || !strings.Contains(string(got["messages"]), "after") {
		t.Fatalf("committed transcript: %s %v", got["messages"], err)
	}
	applying, err = BeginStableCheckpoint(ctx, conn, *stored)
	if err != nil {
		t.Fatal(err)
	}
	got["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000003","role":"user","content":"obsolete","created_at":3,"streaming":false}]`)
	obsolete, err := PrepareExistingSessionWrite(columns, got, freshBase)
	if err != nil {
		t.Fatal(err)
	}
	replacement := link
	replacement.RuntimeSessionID = "00000000-0000-4000-8000-000000000006"
	if err = SaveStableLink(ctx, conn, replacement); err != nil {
		t.Fatal(err)
	}
	if err = CommitStableCheckpoint(ctx, conn, applying, 4, obsolete); err == nil {
		t.Fatal("replaced owner wrote checkpoint")
	}
	stored, err = LoadStableLink(ctx, conn, link.SessionID)
	if err != nil || stored == nil || *stored != replacement {
		t.Fatalf("replacement changed: %+v %v", stored, err)
	}
	got, _, err = LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil || !strings.Contains(string(got["messages"]), "after") {
		t.Fatalf("obsolete owner changed transcript: %s %v", got["messages"], err)
	}
}
