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

func taskColumns(id string) SessionColumns {
	return SessionColumns{ID: id, ProjectID: "00000000-0000-4000-8000-000000000009", Title: "New task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 4}
}

func persistedTasks(t *testing.T, ids ...string) (*sql.DB, *sql.Conn, *LiveSessions) {
	t.Helper()
	rows := make([]SessionColumns, len(ids))
	for i, id := range ids {
		rows[i] = taskColumns(id)
	}
	return persistedRows(t, rows...)
}

func persistedRows(t *testing.T, rows ...SessionColumns) (*sql.DB, *sql.Conn, *LiveSessions) {
	t.Helper()
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	migrations := repositoryMigrations(t)
	requireMigrationCount(t, conn, migrations, len(migrations))
	if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	for i, columns := range rows {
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

func TestPersistedListSideChatAndOrdering(t *testing.T) {
	parent, child := taskColumns(persistedTask), taskColumns(persistedPeer)
	child.SideChatOf = &parent.ID
	child.Title = "Newer"
	child.UpdatedAt = parent.UpdatedAt + 100
	_, conn, live := persistedRows(t, parent, child)
	for _, item := range []struct{ id, link string }{{persistedTask, ""}, {persistedPeer, persistedTask}} {
		row, err := live.Get(item.id)
		if err != nil || row == nil || sessionDetailLoaded(row) || metadataString(row, "side_chat_of") != item.link {
			t.Fatalf("session %s parent %s: %v", item.id, row["side_chat_of"], err)
		}
	}
	// Match the Rust store's direct query, independent of the catalog's own sort.
	rows, err := conn.QueryContext(context.Background(), "SELECT title FROM sessions ORDER BY updated_at DESC")
	if err != nil {
		t.Fatal(err)
	}
	defer rows.Close()
	var titles []string
	for rows.Next() {
		var title string
		if err := rows.Scan(&title); err != nil {
			t.Fatal(err)
		}
		titles = append(titles, title)
	}
	if rows.Err() != nil || len(titles) != 2 || titles[0] != child.Title || titles[1] != parent.Title {
		t.Fatalf("titles %v: %v", titles, rows.Err())
	}
}

func TestPersistedCursorBeforeAndAfterHydration(t *testing.T) {
	cols := taskColumns(persistedTask)
	want := runtimeCursor{RuntimeID: persistedTask, Epoch: persistedPeer, Sequence: 7}
	raw, err := json.Marshal(want)
	if err != nil {
		t.Fatal(err)
	}
	cursor := string(raw)
	cols.RuntimeEventCursor = &cursor
	_, _, live := persistedRows(t, cols)
	row, err := live.Get(persistedTask)
	for _, loaded := range []bool{false, true} {
		if loaded {
			row, err = live.Hydrate(context.Background(), persistedTask)
		}
		if err != nil || sessionDetailLoaded(row) != loaded {
			t.Fatalf("loaded=%t: %v", loaded, err)
		}
		var got runtimeCursor
		if err := json.Unmarshal(row["runtime_event_cursor"], &got); err != nil || got != want {
			t.Fatalf("loaded=%t cursor %+v: %v", loaded, got, err)
		}
	}
}

func TestPersistedColdSaveKeepsHistory(t *testing.T) {
	db, _, live := persistedTasks(t, persistedTask)
	ctx := context.Background()
	before, cols, err := live.BeginColdSessionUpdate(ctx, persistedTask)
	if err != nil || before == nil || sessionDetailLoaded(before) {
		t.Fatalf("expected list row: %v", err)
	}
	if err := live.ApplySessionUpdates(ctx, []LiveSessionChange{{Expected: before, Candidate: cloneSession(before), Columns: cols}}); err != nil {
		t.Fatal(err)
	}
	row, err := persistedCatalog(t, db).Hydrate(ctx, persistedTask)
	if err != nil {
		t.Fatal(err)
	}
	var turns []json.RawMessage
	if err := json.Unmarshal(row["turns"], &turns); err != nil || len(turns) != 1 {
		t.Fatalf("turns %d: %v", len(turns), err)
	}
	var messages []struct{ Content string }
	if err := json.Unmarshal(row["messages"], &messages); err != nil || len(messages) != 2 || messages[0].Content != "First" {
		t.Fatalf("messages %+v: %v", messages, err)
	}
}

func TestPersistedQueueDropsDeliveredID(t *testing.T) {
	db, conn, _ := persistedTasks(t, persistedTask)
	ctx := context.Background()
	// Recreate the stale queue on disk so the writer cannot deduplicate it first.
	const queue = `[{"id":"00000000-0000-4000-8000-000000000011","content":"First","created_at":1},{"id":"00000000-0000-4000-8000-000000000014","content":"still waiting","created_at":5}]`
	if _, err := conn.ExecContext(ctx, "UPDATE session_details SET data=json_set(data,'$.queued_messages',json(?)) WHERE session_id=?", queue, persistedTask); err != nil {
		t.Fatal(err)
	}
	row, err := persistedCatalog(t, db).Hydrate(ctx, persistedTask)
	if err != nil {
		t.Fatal(err)
	}
	var got []struct {
		ID, Content string
		CreatedAt   int `json:"created_at"`
	}
	if err := json.Unmarshal(row["queued_messages"], &got); err != nil || len(got) != 1 || got[0].ID != "00000000-0000-4000-8000-000000000014" || got[0].Content != "still waiting" || got[0].CreatedAt != 5 {
		t.Fatalf("queue %+v: %v", got, err)
	}
}

func TestPersistedLegacySessionWithoutTranscriptBlocks(t *testing.T) {
	cols := taskColumns(persistedTask)
	cols.Provider = "grok"
	db, conn, _ := persistedRows(t, cols)
	ctx := context.Background()
	if _, err := conn.ExecContext(ctx, "UPDATE session_details SET data=json_remove(data,'$.transcript_blocks') WHERE session_id=?", persistedTask); err != nil {
		t.Fatal(err)
	}
	row, err := persistedCatalog(t, db).Hydrate(ctx, persistedTask)
	if err != nil || !sessionDetailLoaded(row) || metadataString(row, "provider") != "grok" || string(row["transcript_blocks"]) != "[]" {
		t.Fatalf("provider %s, blocks %s: %v", row["provider"], row["transcript_blocks"], err)
	}
}

func TestPersistedDeletionKeepsOtherSession(t *testing.T) {
	db, conn, live := persistedTasks(t, persistedTask, persistedPeer)
	ctx := context.Background()
	if _, err := conn.ExecContext(ctx, `CREATE TABLE go_stable_ask_admissions (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, grant_id TEXT NOT NULL, class TEXT NOT NULL, subject_json TEXT NOT NULL, deadline_ms TEXT NOT NULL)`); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `CREATE TABLE go_stable_ask_cards (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, questions_json TEXT NOT NULL)`); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `CREATE TABLE go_stable_ask_answers (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, outcome_json TEXT NOT NULL)`); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `CREATE TABLE go_stable_ask_answer_intents (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, outcome_json TEXT NOT NULL)`); err != nil {
		t.Fatal(err)
	}
	for _, id := range []string{persistedTask, persistedPeer} {
		if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_ask_admissions VALUES (?, ?, '', 1, '', 'cli', '{"type":"agentAsk"}', '0')`, id, id); err != nil {
			t.Fatal(err)
		}
		if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_ask_cards VALUES (?, ?, '[{"question":"private"}]')`, id, id); err != nil {
			t.Fatal(err)
		}
		if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_ask_answers VALUES (?, ?, '{"answer":"private"}')`, id, id); err != nil {
			t.Fatal(err)
		}
		if _, err := conn.ExecContext(ctx, `INSERT INTO go_stable_ask_answer_intents VALUES (?, ?, '{"answer":"private"}')`, id, id); err != nil {
			t.Fatal(err)
		}
		if _, err := conn.ExecContext(ctx, `INSERT INTO stable_runtime_receipts VALUES (?, ?, 1, 'cli', '{"answer":"private"}', 0)`, id, id); err != nil {
			t.Fatal(err)
		}
	}
	if _, err := conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		t.Fatal(err)
	}
	if err := deleteStoredSessionRows(ctx, conn, persistedPeer); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `ROLLBACK`); err != nil {
		t.Fatal(err)
	}
	var subject string
	if err := conn.QueryRowContext(ctx, `SELECT subject_json FROM go_stable_ask_admissions WHERE task_id=?`, persistedPeer).Scan(&subject); err != nil || subject == "null" {
		t.Fatalf("rollback lost admission: %s %v", subject, err)
	}
	plan, err := live.BeginSessionRemoval(ctx, persistedPeer)
	if err != nil {
		t.Fatal(err)
	}
	if err := live.CommitSessionRemoval(ctx, plan); err != nil {
		t.Fatal(err)
	}
	if err := conn.QueryRowContext(ctx, `SELECT subject_json FROM go_stable_ask_admissions WHERE task_id=?`, persistedPeer).Scan(&subject); err != nil || subject != "null" {
		t.Fatalf("removed task retained question: %s %v", subject, err)
	}
	if err := conn.QueryRowContext(ctx, `SELECT subject_json FROM go_stable_ask_admissions WHERE task_id=?`, persistedTask).Scan(&subject); err != nil || subject == "null" {
		t.Fatalf("other task lost question: %s %v", subject, err)
	}
	if err := conn.QueryRowContext(ctx, `SELECT questions_json FROM go_stable_ask_cards WHERE task_id=?`, persistedPeer).Scan(&subject); err != nil || subject != "null" {
		t.Fatalf("removed task retained card: %s %v", subject, err)
	}
	if err := conn.QueryRowContext(ctx, `SELECT outcome_json FROM go_stable_ask_answers WHERE task_id=?`, persistedPeer).Scan(&subject); err != nil || subject != "null" {
		t.Fatalf("removed task retained answer: %s %v", subject, err)
	}
	if err := conn.QueryRowContext(ctx, `SELECT outcome_json FROM go_stable_ask_answer_intents WHERE task_id=?`, persistedPeer).Scan(&subject); err != nil || subject != "null" {
		t.Fatalf("removed task retained intent: %s %v", subject, err)
	}
	if err := conn.QueryRowContext(ctx, `SELECT outcome FROM stable_runtime_receipts WHERE request_id=?`, persistedPeer).Scan(&subject); err != nil || subject != string(stableIngressPending) {
		t.Fatalf("removed task retained receipt outcome: %s %v", subject, err)
	}
	rows, err := LoadSessionColumns(ctx, conn)
	if err != nil || len(rows) != 1 || rows[0].ID != persistedTask {
		t.Fatalf("remaining rows %+v: %v", rows, err)
	}
	restored := persistedCatalog(t, db)
	if row, err := restored.Get(persistedPeer); err != nil || row != nil {
		t.Fatalf("removed session still present: %v", err)
	}
	if row, err := restored.Get(persistedTask); err != nil || row == nil {
		t.Fatalf("missing survivor: %v", err)
	}
}

func TestPersistedCreatorSurvivesStaleSave(t *testing.T) {
	ctx := context.Background()
	parent, child := taskColumns(persistedTask), taskColumns(persistedPeer)
	child.SpawnGroupRoot = &parent.ID
	db, _, live := persistedRows(t, child)
	checkCreator := func(live *LiveSessions, title string) (sessionFields, SessionColumns) {
		t.Helper()
		row, err := live.Get(child.ID)
		if err != nil || sessionDetailLoaded(row) || metadataString(row, "spawn_group_root") != parent.ID || metadataString(row, "title") != title {
			t.Fatalf("list creator %s, title %s: %v", row["spawn_group_root"], row["title"], err)
		}
		before, cols, err := live.BeginSessionUpdate(ctx, child.ID)
		if err != nil || !sessionDetailLoaded(before) || metadataString(before, "spawn_group_root") != parent.ID {
			t.Fatalf("detail creator %s: %v", before["spawn_group_root"], err)
		}
		return before, cols
	}
	before, cols := checkCreator(live, child.Title)
	after := cloneSession(before)
	delete(after, "spawn_group_root")
	cols.SpawnGroupRoot = nil
	// Include an observable edit to prove the stale save reached disk.
	cols.Title = "Updated child"
	after["title"], _ = json.Marshal(cols.Title)
	if err := live.ApplySessionUpdates(ctx, []LiveSessionChange{{Expected: before, Candidate: after, Columns: cols}}); err != nil {
		t.Fatal(err)
	}
	checkCreator(persistedCatalog(t, db), cols.Title)
}

func TestPersistedProviderTitleReplacesPromptOnlyOnce(t *testing.T) {
	ctx := context.Background()
	db, _, live := persistedTasks(t, persistedTask)
	original, cols, err := live.BeginSessionUpdate(ctx, persistedTask)
	if err != nil {
		t.Fatal(err)
	}
	prompt := "Fix image attachment paths"
	cols.AutoTitle = &prompt
	placeholder := cloneSession(original)
	placeholder["auto_title"], _ = json.Marshal(prompt)
	placeholder["auto_title_is_prompt"] = json.RawMessage("true")
	if err := live.ApplySessionUpdates(ctx, []LiveSessionChange{{Expected: original, Candidate: placeholder, Columns: cols}}); err != nil {
		t.Fatal(err)
	}
	const generated = "Repair image attachments"
	for i, name := range []string{generated, "Proceed With Current Task"} {
		live = persistedCatalog(t, db)
		before, cols, err := live.BeginSessionUpdate(ctx, persistedTask)
		if err != nil {
			t.Fatal(err)
		}
		if (string(before["auto_title_is_prompt"]) == "true") != (i == 0) {
			t.Fatalf("before event %d: prompt flag %s", i, before["auto_title_is_prompt"])
		}
		if metadataString(before, "auto_title") != []string{prompt, generated}[i] {
			t.Fatalf("reloaded title %s", before["auto_title"])
		}
		thread := "thread"
		state := StableProjectionState{CodexThread: &thread}
		event := json.RawMessage(fmt.Sprintf(`{"event":{"kind":"turnDelta","delta":{"method":"thread/name/updated","params":{"threadId":"thread","threadName":%q}}}}`, name))
		var emitted []StableDriverEvent
		updated, candidate, err := projectStablePage(cols, before, []json.RawMessage{event}, 9, 9000, func() (string, error) { return "", nil }, &state, &emitted, nil)
		if err != nil || updated.AutoTitle == nil || *updated.AutoTitle != generated || metadataString(candidate, "auto_title") != generated {
			t.Fatalf("event %d: title %s: %v", i, candidate["auto_title"], err)
		}
		if i == 0 {
			if err := live.ApplySessionUpdates(ctx, []LiveSessionChange{{Expected: before, Candidate: candidate, Columns: updated}}); err != nil {
				t.Fatal(err)
			}
		}
	}
}
