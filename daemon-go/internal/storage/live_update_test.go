package storage

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestLiveUpdateFlushRetriesAndFencesConcurrentChanges(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	columns := SessionColumns{ID: liveTestID, ProjectID: "00000000-0000-4000-8000-000000000002", Title: "task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
	projection, err := ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(projection, "detail_loaded")
	projection["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "initial", "created_at": 3, "streaming": false}}
	raw, _ := json.Marshal(projection)
	var fields sessionFields
	if err = json.Unmarshal(raw, &fields); err != nil {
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
	sk, _ := ProjectSession(columns)
	encoded, _ := json.Marshal(sk)
	var skeleton sessionFields
	_ = json.Unmarshal(encoded, &skeleton)
	cold := NewLiveSessions(db)
	modifiedSkeleton := cloneSession(skeleton)
	modifiedSkeleton["title"] = json.RawMessage(`"unsaved title"`)
	if err = cold.Put(modifiedSkeleton); err != nil {
		t.Fatal(err)
	}
	if _, _, err = cold.BeginSessionUpdate(ctx, columns.ID); !errors.Is(err, ErrSessionWriteConflict) {
		t.Fatalf("accepted unsaved cold metadata: %v", err)
	}
	hydrated, baseline, err := LoadSessionForUpdate(ctx, conn, skeleton)
	if err != nil {
		t.Fatal(err)
	}
	diverged := NewLiveSessions(db)
	liveOnly := cloneSession(hydrated)
	liveOnly["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000003","role":"user","content":"unsaved","created_at":3,"streaming":false}]`)
	if err = diverged.Put(liveOnly); err != nil {
		t.Fatal(err)
	}
	if _, _, err = diverged.BeginSessionUpdate(ctx, columns.ID); !errors.Is(err, ErrSessionWriteConflict) {
		t.Fatalf("overwrote live detail: %v", err)
	}
	if got, err := diverged.Get(columns.ID); err != nil || !strings.Contains(string(got["messages"]), "unsaved") {
		t.Fatalf("lost live detail: %s %v", got["messages"], err)
	}
	live := NewLiveSessions(db)
	if err = live.Put(hydrated); err != nil {
		t.Fatal(err)
	}
	if err = live.TrackSessionForUpdate(hydrated, columns, baseline); err != nil {
		t.Fatal(err)
	}
	first := cloneSession(hydrated)
	first["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000003","role":"user","content":"first","created_at":3,"streaming":false}]`)
	if err = live.StageSessionUpdate(hydrated, first, columns); err != nil {
		t.Fatal(err)
	}
	if err = live.Remove(columns.ID); !errors.Is(err, ErrSessionWriteConflict) {
		t.Fatalf("removed dirty session: %v", err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_live BEFORE UPDATE ON transcript_heads BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if err = live.FlushSession(ctx, columns.ID); err == nil {
		t.Fatal("expected failure")
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_live`); err != nil {
		t.Fatal(err)
	}
	var text string
	if err = conn.QueryRowContext(ctx, `SELECT content FROM messages WHERE session_id=?`, columns.ID).Scan(&text); err != nil || text != "initial" {
		t.Fatalf("rollback: %q %v", text, err)
	}
	if err = live.FlushSession(ctx, columns.ID); err != nil {
		t.Fatal(err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT content FROM messages WHERE session_id=?`, columns.ID).Scan(&text); err != nil || text != "first" {
		t.Fatalf("first flush: %q %v", text, err)
	}
	current, err := live.Get(columns.ID)
	if err != nil {
		t.Fatal(err)
	}
	second := cloneSession(current)
	second["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000003","role":"user","content":"second","created_at":3,"streaming":false}]`)
	if err = live.StageSessionUpdate(current, second, columns); err != nil {
		t.Fatal(err)
	}
	if err = live.StageSessionUpdate(current, second, columns); !errors.Is(err, ErrSessionWriteConflict) {
		t.Fatalf("accepted stale edit: %v", err)
	}
	// Hold SQLite's writer lock so the first flush has captured its snapshot
	// while another edit is staged. The later edit must remain dirty.
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() { done <- live.FlushSession(ctx, columns.ID) }()
	deadline := time.Now().Add(3 * time.Second)
	for db.Stats().InUse < 2 {
		if time.Now().After(deadline) {
			_, _ = conn.ExecContext(ctx, "ROLLBACK")
			t.Fatal("flush did not acquire a connection")
		}
		time.Sleep(time.Millisecond)
	}
	third := cloneSession(second)
	third["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000003","role":"user","content":"third","created_at":3,"streaming":false}]`)
	if err = live.StageSessionUpdate(second, third, columns); err != nil {
		_, _ = conn.ExecContext(ctx, "ROLLBACK")
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	if err = <-done; err != nil {
		t.Fatal(err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT content FROM messages WHERE session_id=?`, columns.ID).Scan(&text); err != nil || text != "second" {
		t.Fatalf("in-flight snapshot: %q %v", text, err)
	}
	if err = live.FlushSession(ctx, columns.ID); err != nil {
		t.Fatal(err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT content FROM messages WHERE session_id=?`, columns.ID).Scan(&text); err != nil || text != "third" {
		t.Fatalf("later edit: %q %v", text, err)
	}
	current, err = live.Get(columns.ID)
	if err != nil {
		t.Fatal(err)
	}
	fourth := cloneSession(current)
	fourth["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000003","role":"user","content":"fourth","created_at":3,"streaming":false}]`)
	if err = live.StageSessionUpdate(current, fourth, columns); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `UPDATE transcript_entries SET fingerprint=fingerprint+1 WHERE session_id=?`, columns.ID); err != nil {
		t.Fatal(err)
	}
	if err = live.FlushSession(ctx, columns.ID); !errors.Is(err, ErrSessionWriteConflict) {
		t.Fatalf("external change: %v", err)
	}
	pending, err := live.Get(columns.ID)
	if err != nil || !strings.Contains(string(pending["messages"]), "fourth") {
		t.Fatalf("lost pending edit: %s %v", pending["messages"], err)
	}
	if err = live.Put(pending); !errors.Is(err, ErrSessionWriteConflict) {
		t.Fatalf("replaced dirty session: %v", err)
	}
}
