package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"path/filepath"
	"testing"
	"time"
)

const (
	persistedTask = "00000000-0000-4000-8000-000000000001"
	persistedPeer = "00000000-0000-4000-8000-000000000002"
)

func persistedCatalog(t *testing.T, db *sql.DB) *LiveSessions {
	t.Helper()
	live, err := LoadLiveSessions(context.Background(), db)
	if err != nil {
		t.Fatal(err)
	}
	return live
}

func persistedTasks(t *testing.T, ids ...string) (*sql.DB, *sql.Conn, *LiveSessions) {
	t.Helper()
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	migrations := repositoryMigrations(t)
	requireMigrationCount(t, conn, migrations, len(migrations))
	if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	for i, id := range ids {
		columns := SessionColumns{ID: id, ProjectID: "00000000-0000-4000-8000-000000000009", Title: "New task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 4}
		row, err := ProjectSession(columns)
		if err != nil {
			t.Fatal(err)
		}
		delete(row, "detail_loaded")
		uid := func(n int) string { return fmt.Sprintf("00000000-0000-4000-8000-%012d", 10*(i+1)+n) }
		row["messages"] = []any{
			map[string]any{"id": uid(1), "role": "user", "content": "First", "created_at": 1, "streaming": false},
			map[string]any{"id": uid(2), "role": "assistant", "content": "still here", "created_at": 3, "streaming": false},
		}
		row["turns"] = []any{map[string]any{"id": uid(3), "turn_count": 1, "status": "completed", "started_at": 1, "completed_at": 4}}
		raw, err := json.Marshal(row)
		if err != nil {
			t.Fatal(err)
		}
		create, err := PrepareIndexedNewSessionWrite(columns, sessionSaveFields(string(raw)))
		if err != nil {
			t.Fatal(err)
		}
		if err := create.Write(ctx, conn); err != nil {
			t.Fatal(err)
		}
	}
	if _, err := conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	return db, conn, persistedCatalog(t, db)
}

func TestPersistedHydrationWhileWriterHoldsTransaction(t *testing.T) {
	_, conn, live := persistedTasks(t, persistedTask)
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	row, err := live.Get(persistedTask)
	if err != nil || row == nil || sessionDetailLoaded(row) {
		t.Fatalf("expected list row: %v", err)
	}
	tx, err := conn.BeginTx(ctx, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer tx.Rollback()
	if _, err := tx.ExecContext(ctx, "UPDATE sessions SET title=title"); err != nil {
		t.Fatal(err)
	}
	hydrated, err := live.Hydrate(ctx, persistedTask)
	if err != nil || !sessionDetailLoaded(hydrated) {
		t.Fatalf("hydrate: %v", err)
	}
	var turns []struct{ ID, Status string }
	if err := json.Unmarshal(hydrated["turns"], &turns); err != nil || len(turns) != 1 || turns[0].ID != "00000000-0000-4000-8000-000000000013" || turns[0].Status != "completed" {
		t.Fatalf("turns %+v: %v", turns, err)
	}
	if err := tx.Rollback(); err != nil {
		t.Fatal(err)
	}
}

func TestPersistedColdRenameKeepsTranscript(t *testing.T) {
	db, _, live := persistedTasks(t, persistedTask)
	ctx := context.Background()
	before, cols, err := live.BeginColdSessionUpdate(ctx, persistedTask)
	if err != nil || before == nil || sessionDetailLoaded(before) {
		t.Fatalf("expected list row: %v", err)
	}
	after := cloneSession(before)
	cols.Title = "Renamed task"
	after["title"], _ = json.Marshal(cols.Title)
	if err := live.ApplySessionUpdates(ctx, []LiveSessionChange{{Expected: before, Candidate: after, Columns: cols}}); err != nil {
		t.Fatal(err)
	}
	restored, err := persistedCatalog(t, db).Hydrate(ctx, persistedTask)
	if err != nil || metadataString(restored, "title") != cols.Title {
		t.Fatalf("reloaded title %s: %v", restored["title"], err)
	}
	var messages []struct{ Content string }
	if err := json.Unmarshal(restored["messages"], &messages); err != nil || len(messages) != 2 || messages[1].Content != "still here" {
		t.Fatalf("messages %+v: %v", messages, err)
	}
}

func requirePersistedTitle(t *testing.T, conn *sql.Conn, id, want string) {
	t.Helper()
	var title string
	if err := conn.QueryRowContext(context.Background(), "SELECT title FROM sessions WHERE id=?", id).Scan(&title); err != nil || title != want {
		t.Fatalf("title %q want %q: %v", title, want, err)
	}
}

func TestPersistedReopenSkipsUntouchedSession(t *testing.T) {
	_, conn, live := persistedTasks(t, persistedTask)
	ctx := context.Background()
	row, err := live.Get(persistedTask)
	if err != nil || metadataString(row, "title") != "New task" || sessionDetailLoaded(row) {
		t.Fatalf("expected original list row: %v", err)
	}
	if _, err := conn.ExecContext(ctx, "UPDATE sessions SET title='untouched'"); err != nil {
		t.Fatal(err)
	}
	if err := live.FlushSession(ctx, persistedTask); err != nil {
		t.Fatal(err)
	}
	requirePersistedTitle(t, conn, persistedTask, "untouched")
}

func TestPersistedFlushRequiresStagedEdit(t *testing.T) {
	_, conn, live := persistedTasks(t, persistedTask)
	ctx := context.Background()
	candidate, cols, err := live.BeginSessionUpdate(ctx, persistedTask)
	if err != nil {
		t.Fatal(err)
	}
	// Deliberately bypass staging, as in the Rust dirty-set regression.
	live.mu.Lock()
	live.sessions[persistedTask]["title"] = json.RawMessage(`"bypassed"`)
	live.mu.Unlock()
	if err := live.FlushSession(ctx, persistedTask); err != nil {
		t.Fatal(err)
	}
	requirePersistedTitle(t, conn, persistedTask, "New task")
	current, err := live.Get(persistedTask)
	if err != nil || metadataString(current, "title") != "bypassed" {
		t.Fatalf("unmarked edit lost: %v", err)
	}
	cols.Title = "marked"
	candidate["title"] = json.RawMessage(`"marked"`)
	if err := live.StageSessionUpdate(current, candidate, cols); err != nil {
		t.Fatal(err)
	}
	if err := live.FlushSession(ctx, persistedTask); err != nil {
		t.Fatal(err)
	}
	requirePersistedTitle(t, conn, persistedTask, "marked")
}

func TestPersistedFlushLeavesCleanPeerUntouched(t *testing.T) {
	_, conn, live := persistedTasks(t, persistedTask, persistedPeer)
	ctx := context.Background()
	if _, _, err := live.BeginSessionUpdate(ctx, persistedPeer); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, "UPDATE sessions SET title='untouched' WHERE id=?", persistedPeer); err != nil {
		t.Fatal(err)
	}
	before, cols, err := live.BeginSessionUpdate(ctx, persistedTask)
	if err != nil {
		t.Fatal(err)
	}
	after := cloneSession(before)
	for key, item := range map[string]string{
		"turns":    `{"id":"00000000-0000-4000-8000-000000000030","turn_count":2,"status":"completed","started_at":5,"completed_at":6}`,
		"messages": `{"id":"00000000-0000-4000-8000-000000000031","role":"user","content":"Second","created_at":5,"streaming":false}`,
	} {
		var items []json.RawMessage
		if err := json.Unmarshal(after[key], &items); err != nil {
			t.Fatal(err)
		}
		after[key], _ = json.Marshal(append(items, json.RawMessage(item)))
	}
	cols.UpdatedAt = 6
	after["updated_at"] = json.RawMessage("6")
	if err := live.StageSessionUpdate(before, after, cols); err != nil {
		t.Fatal(err)
	}
	if err := live.FlushSessions(ctx, []string{persistedTask, persistedPeer}); err != nil {
		t.Fatal(err)
	}
	requirePersistedTitle(t, conn, persistedPeer, "untouched")
	var content string
	if err := conn.QueryRowContext(ctx, "SELECT content FROM messages WHERE session_id=? AND position=2", persistedTask).Scan(&content); err != nil || content != "Second" {
		t.Fatalf("saved message %q: %v", content, err)
	}
}
