package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"testing"
)

func TestNewSessionWriteRollsBackAndProtectsExistingData(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	columns := SessionColumns{ID: "00000000-0000-4000-8000-000000000001", ProjectID: "00000000-0000-4000-8000-000000000002", Title: "created", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
	session, err := ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	session["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "original", "created_at": 3, "streaming": false}}
	data, err := json.Marshal(session)
	if err != nil {
		t.Fatal(err)
	}
	var fields map[string]json.RawMessage
	if err = json.Unmarshal(data, &fields); err != nil {
		t.Fatal(err)
	}
	prepared, err := PrepareNewSessionWrite(columns, fields)
	if err != nil {
		t.Fatal(err)
	}
	fields["messages"] = json.RawMessage(`[]`)
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER fail_message BEFORE INSERT ON messages BEGIN SELECT RAISE(ABORT,'message failure'); END`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = prepared.Write(ctx, conn); err == nil {
		t.Fatal("expected message insertion failure")
	}
	if _, err = conn.ExecContext(ctx, "ROLLBACK"); err != nil {
		t.Fatal(err)
	}
	var count int
	if err = conn.QueryRowContext(ctx, "SELECT count(*) FROM sessions").Scan(&count); err != nil || count != 0 {
		t.Fatalf("partial session: %d %v", count, err)
	}
	if _, err = conn.ExecContext(ctx, "DROP TRIGGER fail_message"); err != nil {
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
	var content, detail string
	if err = conn.QueryRowContext(ctx, "SELECT content FROM messages WHERE session_id=?", columns.ID).Scan(&content); err != nil || content != "original" {
		t.Fatalf("detached message = %q: %v", content, err)
	}
	if err = conn.QueryRowContext(ctx, "SELECT data FROM session_details WHERE session_id=?", columns.ID).Scan(&detail); err != nil {
		t.Fatal(err)
	}
	var stored map[string]json.RawMessage
	if err = json.Unmarshal([]byte(detail), &stored); err != nil {
		t.Fatal(err)
	}
	if _, exists := stored["messages"]; exists {
		t.Fatal("detail duplicated messages")
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = prepared.Write(ctx, conn); err == nil {
		t.Fatal("existing session was overwritten")
	}
	if _, err = conn.ExecContext(ctx, "ROLLBACK"); err != nil {
		t.Fatal(err)
	}
}

func TestNewSessionWriteRejectsOrphanedHistory(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	columns := SessionColumns{ID: "00000000-0000-4000-8000-000000000001", ProjectID: "00000000-0000-4000-8000-000000000002", Provider: "codex", Status: "idle"}
	detail, _ := ProjectSession(columns)
	data, _ := json.Marshal(detail)
	var fields map[string]json.RawMessage
	_ = json.Unmarshal(data, &fields)
	prepared, err := PrepareNewSessionWrite(columns, fields)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "INSERT INTO session_details(session_id,data) VALUES(?,?)", columns.ID, `{"valuable":"orphan"}`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = prepared.Write(ctx, conn); err == nil {
		t.Fatal("orphaned detail accepted")
	}
	if _, err = conn.ExecContext(ctx, "ROLLBACK"); err != nil {
		t.Fatal(err)
	}
	var got string
	if err = conn.QueryRowContext(ctx, "SELECT data FROM session_details WHERE session_id=?", columns.ID).Scan(&got); err != nil || got != `{"valuable":"orphan"}` {
		t.Fatalf("orphan changed: %s %v", got, err)
	}
}

func TestIndexedNewSessionWriteRollsBackOnIndexFailure(t *testing.T) {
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
	value["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "first", "created_at": 3, "streaming": false}}
	encoded, _ := json.Marshal(value)
	var fields map[string]json.RawMessage
	if err = json.Unmarshal(encoded, &fields); err != nil {
		t.Fatal(err)
	}
	write, err := PrepareIndexedNewSessionWrite(columns, fields)
	if err != nil {
		t.Fatal(err)
	}
	fields["detail_loaded"] = json.RawMessage(`false`)
	if _, err := PrepareIndexedNewSessionWrite(columns, fields); err == nil {
		t.Fatal("unhydrated session was indexed")
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_index BEFORE INSERT ON transcript_heads BEGIN SELECT RAISE(ABORT,'index failure'); END`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = write.Write(ctx, conn); err == nil {
		t.Fatal("expected index failure")
	}
	if _, err = conn.ExecContext(ctx, "ROLLBACK"); err != nil {
		t.Fatal(err)
	}
	for _, table := range []string{"sessions", "session_details", "messages", "transcript_entries", "transcript_heads"} {
		var count int
		if err = conn.QueryRowContext(ctx, "SELECT count(*) FROM "+table).Scan(&count); err != nil || count != 0 {
			t.Fatalf("partial %s: %d %v", table, count, err)
		}
	}
}
