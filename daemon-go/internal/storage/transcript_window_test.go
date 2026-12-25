package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"strings"
	"testing"
	"unicode/utf8"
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

func TestAroundWindowRetainsOversizedAnchorWithRangedContent(t *testing.T) {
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
	const entryID = "00000000-0000-4000-8000-000000000003"
	content := strings.Repeat("🙂\"\\A<&>\u2028", 2400)
	display := strings.Repeat("文字", 1600)
	value["messages"] = []any{map[string]any{"id": entryID, "role": "user", "content": content, "display_content": display, "created_at": 3, "streaming": false}}
	raw, err := json.Marshal(value)
	if err != nil {
		t.Fatal(err)
	}
	var session map[string]json.RawMessage
	if err := json.Unmarshal(raw, &session); err != nil {
		t.Fatal(err)
	}
	write, err := PrepareIndexedNewSessionWrite(cols, session)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err := write.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	anchor, limit, budget := entryID, uint32(1), uint32(4096)
	window, err := ReadTranscriptWindow(ctx, conn, TranscriptWindowRequest{SessionID: cols.ID, Target: TranscriptWindowTarget{Kind: "around", EntryID: &anchor}, MaxEntries: &limit, MaxBytes: &budget, DeferNavigation: true})
	if err != nil || window == nil || window.InvalidCursor || len(window.Entries) != 1 {
		t.Fatalf("oversized anchor: %+v %v", window, err)
	}
	entry := window.Entries[0]
	wire, err := json.Marshal(entry)
	if err != nil || len(wire)+2 > int(budget) {
		t.Fatalf("anchor exceeds entry budget: %d %v", len(wire)+2, err)
	}
	inline, ok := entry.Data.Message["content"].(string)
	if !ok || !utf8.ValidString(inline) || !strings.HasPrefix(content, inline) || entry.Data.ContentWindow == nil || entry.Data.ContentWindow["len"] != uint64(len(inline)) || entry.Data.ContentWindow["total"] != uint64(len(content)) {
		t.Fatalf("invalid inline content or continuation: %+v", entry.Data.ContentWindow)
	}
	inlineDisplay, ok := entry.Data.Message["display_content"].(string)
	if !ok || !utf8.ValidString(inlineDisplay) || !strings.HasPrefix(display, inlineDisplay) {
		t.Fatal("invalid inline display content")
	}
	for _, tc := range []struct{ field, prefix, expected string }{{"content", inline, content}, {"displayContent", inlineDisplay, display}} {
		payload, err := ReadTranscriptPayload(ctx, conn, TranscriptPayloadRequest{SessionID: cols.ID, EntryID: entryID, Field: tc.field, ExpectedRevision: &entry.Revision, Offset: uint64(len(tc.prefix)), Limit: 65536})
		if err != nil || payload == nil || payload.Stale || payload.Unavailable != nil || !payload.Complete || tc.prefix+payload.Content != tc.expected {
			t.Fatalf("%s continuation did not recover original: %v", tc.field, err)
		}
	}
	if err := fitWindowAnchor(&entry, 1); err == nil {
		t.Fatal("expected an error when non-text metadata exceeds the budget")
	}
	latest, err := ReadTranscriptWindow(ctx, conn, TranscriptWindowRequest{SessionID: cols.ID, Target: TranscriptWindowTarget{Kind: "latest"}, MaxEntries: &limit, MaxBytes: &budget, DeferNavigation: true})
	if err != nil || latest == nil || len(latest.Entries) != 1 || latest.Entries[0].id != entryID {
		t.Fatalf("latest window lost its oversized last entry: %v", err)
	}
	wire, err = json.Marshal(latest.Entries[0])
	if err != nil || len(wire)+2 > int(budget) {
		t.Fatalf("latest entry exceeds budget: %d %v", len(wire)+2, err)
	}
	latestEntry := latest.Entries[0]
	for _, tc := range []struct{ field, key, expected string }{{"content", "content", content}, {"displayContent", "display_content", display}} {
		prefix, ok := latestEntry.Data.Message[tc.key].(string)
		if !ok || !utf8.ValidString(prefix) || !strings.HasPrefix(tc.expected, prefix) {
			t.Fatalf("invalid latest %s prefix", tc.field)
		}
		payload, err := ReadTranscriptPayload(ctx, conn, TranscriptPayloadRequest{SessionID: cols.ID, EntryID: entryID, Field: tc.field, ExpectedRevision: &latestEntry.Revision, Offset: uint64(len(prefix)), Limit: 65536})
		if err != nil || payload == nil || payload.Stale || payload.Unavailable != nil || !payload.Complete || prefix+payload.Content != tc.expected {
			t.Fatalf("latest %s continuation did not recover original: %v", tc.field, err)
		}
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

func TestRecoveryMetadataBudgetRejectsOversizedStoredFields(t *testing.T) {
	const task = "00000000-0000-4000-8000-000000000001"
	for _, tc := range []struct {
		name, sql string
		value     string
	}{
		{"queued", `UPDATE transcript_heads SET queued_messages=? WHERE session_id=?`, `[{"content":"` + strings.Repeat("q", 8192) + `"}]`},
		{"header", `UPDATE transcript_heads SET session_header=? WHERE session_id=?`, `{"padding":"` + strings.Repeat("h", 8192) + `"}`},
		{"session", `UPDATE sessions SET title=? WHERE id=?`, strings.Repeat("s", 8192)},
		{"turn", `INSERT INTO transcript_turns (data,session_id,turn_id,turn_count,position) VALUES(?,?, '00000000-0000-4000-8000-000000000004',1,0)`, strings.Repeat("t", 8192)},
	} {
		t.Run(tc.name, func(t *testing.T) {
			ctx := context.Background()
			db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
			defer db.Close()
			defer conn.Close()
			if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
				t.Fatal(err)
			}
			cols := SessionColumns{ID: task, ProjectID: "00000000-0000-4000-8000-000000000002", Title: "task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
			session, err := ProjectSession(cols)
			if err != nil {
				t.Fatal(err)
			}
			delete(session, "detail_loaded")
			encoded, err := json.Marshal(session)
			if err != nil {
				t.Fatal(err)
			}
			var detail map[string]json.RawMessage
			if err := json.Unmarshal(encoded, &detail); err != nil {
				t.Fatal(err)
			}
			prepared, err := PrepareIndexedNewSessionWrite(cols, detail)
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
			if _, err = conn.ExecContext(ctx, tc.sql, tc.value, task); err != nil {
				t.Fatal(err)
			}
			budget := uint64(4096)
			_, err = ReadTranscriptWindow(ctx, conn, TranscriptWindowRequest{SessionID: task, Target: TranscriptWindowTarget{Kind: "latest"}, DeferNavigation: true, MetadataBudget: &budget})
			if err == nil || !strings.Contains(err.Error(), "metadata exceeds the byte budget") {
				t.Fatalf("expected metadata budget error, got %v", err)
			}
			var unchanged string
			if err := conn.QueryRowContext(ctx, "SELECT id FROM sessions WHERE id=?", task).Scan(&unchanged); err != nil || unchanged != task {
				t.Fatalf("session changed: %s %v", unchanged, err)
			}
		})
	}
}

func TestRecoveryMetadataBudgetKeepsNewestSuffixAndOlderCursor(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	cols := SessionColumns{ID: "00000000-0000-4000-8000-000000000001", ProjectID: "00000000-0000-4000-8000-000000000002", Title: "task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
	session, err := ProjectSession(cols)
	if err != nil {
		t.Fatal(err)
	}
	delete(session, "detail_loaded")
	older := "00000000-0000-4000-8000-000000000003"
	newer := "00000000-0000-4000-8000-000000000004"
	session["messages"] = []any{map[string]any{"id": older, "role": "user", "content": "older", "created_at": 3, "streaming": false}, map[string]any{"id": newer, "role": "user", "content": "newer", "created_at": 4, "streaming": false}}
	encoded, err := json.Marshal(session)
	if err != nil {
		t.Fatal(err)
	}
	var detail map[string]json.RawMessage
	if err := json.Unmarshal(encoded, &detail); err != nil {
		t.Fatal(err)
	}
	prepared, err := PrepareIndexedNewSessionWrite(cols, detail)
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
	huge := strings.Repeat(" ", 16000) + "[]"
	if _, err = conn.ExecContext(ctx, "UPDATE messages SET attachments=? WHERE id=?", huge, older); err != nil {
		t.Fatal(err)
	}
	budget := uint64(8192)
	window, err := ReadTranscriptWindow(ctx, conn, TranscriptWindowRequest{SessionID: cols.ID, Target: TranscriptWindowTarget{Kind: "latest"}, DeferNavigation: true, MetadataBudget: &budget})
	if err != nil || len(window.Entries) != 1 || window.Entries[0].id != newer || !window.HasMoreBefore || window.Previous == nil {
		t.Fatalf("latest: %+v %v", window, err)
	}
	previous, err := ReadTranscriptWindow(ctx, conn, TranscriptWindowRequest{SessionID: cols.ID, Target: TranscriptWindowTarget{Kind: "before", Cursor: window.Previous}, DeferNavigation: true})
	if err != nil || len(previous.Entries) != 1 || previous.Entries[0].id != older {
		t.Fatalf("previous: %+v %v", previous, err)
	}
	if _, err = conn.ExecContext(ctx, "UPDATE messages SET attachments=? WHERE id=?", huge, newer); err != nil {
		t.Fatal(err)
	}
	_, err = ReadTranscriptWindow(ctx, conn, TranscriptWindowRequest{SessionID: cols.ID, Target: TranscriptWindowTarget{Kind: "latest"}, DeferNavigation: true, MetadataBudget: &budget})
	if err == nil || !strings.Contains(err.Error(), "metadata exceeds the byte budget") {
		t.Fatalf("oversized newest: %v", err)
	}
}
