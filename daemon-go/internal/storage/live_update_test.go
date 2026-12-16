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

func TestLiveUpdateBatchIsAtomic(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	columns := []SessionColumns{
		{ID: "00000000-0000-4000-8000-000000000001", ProjectID: "00000000-0000-4000-8000-000000000009", Title: "first", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2},
		{ID: "00000000-0000-4000-8000-000000000002", ProjectID: "00000000-0000-4000-8000-000000000009", Title: "second", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2},
	}
	live := NewLiveSessions(db)
	changes := make([]LiveSessionChange, 0, 2)
	for i, col := range columns {
		row, err := ProjectSession(col)
		if err != nil {
			t.Fatal(err)
		}
		delete(row, "detail_loaded")
		msgID := "00000000-0000-4000-8000-00000000000" + string(rune('3'+i))
		row["messages"] = []any{map[string]any{"id": msgID, "role": "user", "content": "old", "created_at": 3, "streaming": false}}
		raw, _ := json.Marshal(row)
		var fields sessionFields
		if err = json.Unmarshal(raw, &fields); err != nil {
			t.Fatal(err)
		}
		create, err := PrepareIndexedNewSessionWrite(col, fields)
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
		projection, _ := ProjectSession(col)
		raw, _ = json.Marshal(projection)
		var skeleton sessionFields
		_ = json.Unmarshal(raw, &skeleton)
		if err = live.Put(skeleton); err != nil {
			t.Fatal(err)
		}
		hydrated, savedColumns, err := live.BeginSessionUpdate(ctx, col.ID)
		if err != nil {
			t.Fatal(err)
		}
		candidate := cloneSession(hydrated)
		data, _ := json.Marshal([]any{map[string]any{"id": msgID, "role": "user", "content": "new", "created_at": 3, "streaming": false}})
		candidate["messages"] = data
		changes = append(changes, LiveSessionChange{Expected: hydrated, Candidate: candidate, Columns: savedColumns})
	}
	invalid := append([]LiveSessionChange(nil), changes...)
	invalid[1].Candidate = cloneSession(invalid[1].Candidate)
	invalid[1].Candidate["messages"] = json.RawMessage(`null`)
	if err := live.StageSessionUpdates(invalid); err == nil {
		t.Fatal("accepted invalid batch")
	}
	first, err := live.Get(columns[0].ID)
	if err != nil || strings.Contains(string(first["messages"]), "new") {
		t.Fatalf("partial live batch: %s %v", first["messages"], err)
	}
	if err = live.StageSessionUpdates(changes); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_second BEFORE UPDATE ON session_details WHEN NEW.session_id='00000000-0000-4000-8000-000000000002' BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	ids := []string{columns[0].ID, columns[1].ID}
	if err = live.FlushSessions(ctx, ids); err == nil {
		t.Fatal("expected second write to fail")
	}
	var count int
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE content='new'`).Scan(&count); err != nil || count != 0 {
		t.Fatalf("partial disk batch: %d %v", count, err)
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_second`); err != nil {
		t.Fatal(err)
	}
	if err = live.FlushSessions(ctx, ids); err != nil {
		t.Fatal(err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE content='new'`).Scan(&count); err != nil || count != 2 {
		t.Fatalf("batch retry: %d %v", count, err)
	}
	for i := range changes {
		current, err := live.Get(columns[i].ID)
		if err != nil {
			t.Fatal(err)
		}
		candidate := cloneSession(current)
		candidate["messages"] = json.RawMessage(strings.Replace(string(current["messages"]), `"new"`, `"committed"`, 1))
		changes[i].Expected, changes[i].Candidate = current, candidate
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_second BEFORE UPDATE ON session_details WHEN NEW.session_id='00000000-0000-4000-8000-000000000002' BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if err = live.ApplySessionUpdates(ctx, changes); err == nil {
		t.Fatal("expected command write failure")
	}
	for _, col := range columns {
		got, err := live.Get(col.ID)
		if err != nil || strings.Contains(string(got["messages"]), "committed") {
			t.Fatalf("failed command published state: %s %v", got["messages"], err)
		}
	}
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE content='committed'`).Scan(&count); err != nil || count != 0 {
		t.Fatalf("failed command changed disk: %d %v", count, err)
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_second`); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() { done <- live.ApplySessionUpdates(ctx, changes) }()
	deadline := time.Now().Add(3 * time.Second)
	for db.Stats().InUse < 2 {
		if time.Now().After(deadline) {
			_, _ = conn.ExecContext(ctx, "ROLLBACK")
			t.Fatal("command did not acquire a connection")
		}
		time.Sleep(time.Millisecond)
	}
	if err = live.StageSessionUpdate(changes[0].Expected, changes[0].Candidate, changes[0].Columns); !errors.Is(err, ErrSessionWriteConflict) {
		_, _ = conn.ExecContext(ctx, "ROLLBACK")
		t.Fatalf("concurrent edit not fenced: %v", err)
	}
	for _, col := range columns {
		got, err := live.Get(col.ID)
		if err != nil || strings.Contains(string(got["messages"]), "committed") {
			_, _ = conn.ExecContext(ctx, "ROLLBACK")
			t.Fatalf("uncommitted state visible: %s %v", got["messages"], err)
		}
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	if err = <-done; err != nil {
		t.Fatal(err)
	}
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE content='committed'`).Scan(&count); err != nil || count != 2 {
		t.Fatalf("command commit: %d %v", count, err)
	}
	for _, col := range columns {
		got, err := live.Get(col.ID)
		if err != nil || !strings.Contains(string(got["messages"]), "committed") {
			t.Fatalf("committed state missing: %s %v", got["messages"], err)
		}
	}
	parent, _ := live.Get(columns[0].ID)
	child, _ := live.Get(columns[1].ID)
	candidate := cloneSession(parent)
	candidate["messages"] = json.RawMessage(strings.Replace(string(parent["messages"]), `"committed"`, `"parent updated"`, 1))
	parentChange := []LiveSessionChange{{Expected: parent, Candidate: candidate, Columns: columns[0]}}
	if err = live.ApplySessionChanges(ctx, parentChange, []map[string]json.RawMessage{parent}); err == nil {
		t.Fatal("accepted update and deletion of same session")
	}
	if _, err = conn.ExecContext(ctx, `UPDATE transcript_entries SET fingerprint=fingerprint+1 WHERE session_id=?`, columns[1].ID); err != nil {
		t.Fatal(err)
	}
	if err = live.ApplySessionChanges(ctx, parentChange, []map[string]json.RawMessage{child}); !errors.Is(err, ErrSessionWriteConflict) {
		t.Fatalf("stale deletion was not fenced: %v", err)
	}
	if _, err = conn.ExecContext(ctx, `UPDATE transcript_entries SET fingerprint=fingerprint-1 WHERE session_id=?`, columns[1].ID); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER reject_removal BEFORE DELETE ON transcript_entries WHEN OLD.session_id='00000000-0000-4000-8000-000000000002' BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if err = live.ApplySessionChanges(ctx, parentChange, []map[string]json.RawMessage{child}); err == nil {
		t.Fatal("expected removal failure")
	}
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE content='parent updated'`).Scan(&count); err != nil || count != 0 {
		t.Fatalf("partial update: %d %v", count, err)
	}
	if current, _ := live.Get(columns[1].ID); current == nil {
		t.Fatal("failed deletion removed live child")
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER reject_removal`); err != nil {
		t.Fatal(err)
	}
	if err = live.ApplySessionChanges(ctx, parentChange, []map[string]json.RawMessage{child}); err != nil {
		t.Fatal(err)
	}
	if current, _ := live.Get(columns[1].ID); current != nil {
		t.Fatal("deleted child remains live")
	}
	for _, table := range []string{"sessions", "session_details", "messages", "transcript_entries", "transcript_payloads", "transcript_turns", "transcript_heads"} {
		key := "session_id"
		if table == "sessions" {
			key = "id"
		}
		if err = conn.QueryRowContext(ctx, "SELECT count(*) FROM "+table+" WHERE "+key+"=?", columns[1].ID).Scan(&count); err != nil || count != 0 {
			t.Fatalf("orphan in %s: %d %v", table, count, err)
		}
	}
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE content='parent updated'`).Scan(&count); err != nil || count != 1 {
		t.Fatalf("parent update: %d %v", count, err)
	}
	parent, err = live.Get(columns[0].ID)
	if err != nil {
		t.Fatal(err)
	}
	rename, err := DecodeTaskMetadataEdit(json.RawMessage(`{"type":"rename","title":"  durable title  "}`))
	if err != nil {
		t.Fatal(err)
	}
	config, err := DecodeTaskMetadataEdit(json.RawMessage(`{"type":"configuration","configuration":{"provider":"claude","options":{"mode":"ask","model":"chosen","reasoningEffort":"high","serviceTier":"fast","contextWindow":"long"}},"auto_route":true,"route_decision":null}`))
	if err != nil {
		t.Fatal(err)
	}
	plan, err := PlanTaskMetadataBatch(TaskMetadataContext{Sessions: []map[string]json.RawMessage{parent}, Now: func() uint64 { return 100 }}, []TaskMetadataUpdate{{SessionID: columns[0].ID, Edit: rename}, {SessionID: columns[0].ID, Edit: config}})
	if err != nil {
		t.Fatal(err)
	}
	candidate = plan.Sessions[0]
	newColumns, err := TaskMetadataColumns(columns[0], candidate)
	if err != nil {
		t.Fatal(err)
	}
	if err = live.ApplySessionUpdates(ctx, []LiveSessionChange{{Expected: parent, Candidate: candidate, Columns: newColumns}}); err != nil {
		t.Fatal(err)
	}
	rows, err := querySessionColumns(ctx, conn, columns[0].ID)
	if err != nil || len(rows) != 1 {
		t.Fatalf("reload columns: %v %v", rows, err)
	}
	projection, err := ProjectSession(rows[0])
	if err != nil {
		t.Fatal(err)
	}
	for key, want := range map[string]any{"title": "durable title", "provider": "claude", "runtime_mode": "ask", "model": "chosen", "reasoning_effort": "high", "service_tier": "fast", "context_window": "long", "auto_route": true} {
		if projection[key] != want {
			t.Errorf("reload %s=%v want %v", key, projection[key], want)
		}
	}
	if rows[0].MetadataRevision != 2 || rows[0].UpdatedAt != 100 {
		t.Fatalf("metadata revision/timestamp: %+v", rows[0])
	}
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE content='parent updated'`).Scan(&count); err != nil || count != 1 {
		t.Fatalf("metadata edit damaged transcript: %d %v", count, err)
	}
}

func TestColdMetadataFencesStaleBaselineAndKeepsDetail(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	columns := SessionColumns{ID: liveTestID, ProjectID: "00000000-0000-4000-8000-000000000002", Title: "old", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
	row, err := ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(row, "detail_loaded")
	row["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "keep", "created_at": 3, "streaming": false}}
	raw, _ := json.Marshal(row)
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
	var before string
	if err = conn.QueryRowContext(ctx, `SELECT data FROM session_details WHERE session_id=?`, columns.ID).Scan(&before); err != nil {
		t.Fatal(err)
	}
	projection, _ := ProjectSession(columns)
	raw, _ = json.Marshal(projection)
	var skeleton sessionFields
	_ = json.Unmarshal(raw, &skeleton)
	live := NewLiveSessions(db)
	if err = live.Put(skeleton); err != nil {
		t.Fatal(err)
	}
	original, baseColumns, err := live.BeginColdSessionUpdate(ctx, columns.ID)
	if err != nil {
		t.Fatal(err)
	}
	edit, err := DecodeTaskMetadataEdit(json.RawMessage(`{"type":"rename","title":"new"}`))
	if err != nil {
		t.Fatal(err)
	}
	plan, err := PlanTaskMetadataBatch(TaskMetadataContext{Sessions: []map[string]json.RawMessage{original}, Now: func() uint64 { return 10 }}, []TaskMetadataUpdate{{SessionID: columns.ID, Edit: edit}})
	if err != nil {
		t.Fatal(err)
	}
	candidate := plan.Sessions[0]
	nextColumns, err := TaskMetadataColumns(baseColumns, candidate)
	if err != nil {
		t.Fatal(err)
	}
	change := []LiveSessionChange{{Expected: original, Candidate: candidate, Columns: nextColumns}}
	if _, err = conn.ExecContext(ctx, `UPDATE transcript_entries SET fingerprint=fingerprint+1 WHERE session_id=?`, columns.ID); err != nil {
		t.Fatal(err)
	}
	if err = live.ApplySessionUpdates(ctx, change); !errors.Is(err, ErrSessionWriteConflict) {
		t.Fatalf("stale baseline accepted: %v", err)
	}
	if _, err = conn.ExecContext(ctx, `UPDATE transcript_entries SET fingerprint=fingerprint-1 WHERE session_id=?`, columns.ID); err != nil {
		t.Fatal(err)
	}
	if err = live.ApplySessionUpdates(ctx, change); err != nil {
		t.Fatal(err)
	}
	var after, title string
	if err = conn.QueryRowContext(ctx, `SELECT d.data,s.title FROM session_details d JOIN sessions s ON s.id=d.session_id WHERE s.id=?`, columns.ID).Scan(&after, &title); err != nil || after != before || title != "new" {
		t.Fatalf("cold write: title=%q detail changed=%v err=%v", title, after != before, err)
	}
}

func TestMissingDetailDraftTransitionRollsBack(t *testing.T) {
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
	row["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "orphaned", "created_at": 3, "streaming": false}}
	raw, _ := json.Marshal(row)
	var fields sessionFields
	_ = json.Unmarshal(raw, &fields)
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
	if _, err = conn.ExecContext(ctx, `DELETE FROM session_details WHERE session_id=?`, columns.ID); err != nil {
		t.Fatal(err)
	}
	projection, _ := ProjectSession(columns)
	raw, _ = json.Marshal(projection)
	var skeleton sessionFields
	_ = json.Unmarshal(raw, &skeleton)
	live := NewLiveSessions(db)
	if err = live.Put(skeleton); err != nil {
		t.Fatal(err)
	}
	hydrated, baselineColumns, err := live.BeginSessionUpdate(ctx, columns.ID)
	if err != nil {
		t.Fatal(err)
	}
	edit, err := DecodeTaskMetadataEdit(json.RawMessage(`{"type":"workspace","workspace":{"kind":"worktree","path":"/tree"},"moved_from":"/repo"}`))
	if err != nil {
		t.Fatal(err)
	}
	plan, err := PlanTaskMetadataBatch(TaskMetadataContext{Sessions: []map[string]json.RawMessage{hydrated}, ProjectPaths: map[string]string{columns.ProjectID: "/repo"}, Now: func() uint64 { return 10 }}, []TaskMetadataUpdate{{SessionID: columns.ID, Edit: edit}})
	if err != nil {
		t.Fatal(err)
	}
	candidate := plan.Sessions[0]
	newColumns, err := TaskMetadataColumns(baselineColumns, candidate)
	if err != nil {
		t.Fatal(err)
	}
	changes := []LiveSessionChange{{Expected: hydrated, Candidate: candidate, Columns: newColumns}}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER fail_missing BEFORE DELETE ON messages BEGIN SELECT RAISE(ABORT,'injected'); END`); err != nil {
		t.Fatal(err)
	}
	if err = live.ApplySessionUpdates(ctx, changes); err == nil {
		t.Fatal("expected deletion failure")
	}
	var n int
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM messages WHERE session_id=?`, columns.ID).Scan(&n); err != nil || n != 1 {
		t.Fatalf("rollback orphaned message: %d %v", n, err)
	}
	if got, _ := live.Get(columns.ID); metadataPresent(got, "workspace") {
		t.Fatalf("failed move published: %s", got["workspace"])
	}
	if _, err = conn.ExecContext(ctx, `DROP TRIGGER fail_missing`); err != nil {
		t.Fatal(err)
	}
	if err = live.ApplySessionUpdates(ctx, changes); err != nil {
		t.Fatal(err)
	}
	for _, table := range []string{"sessions", "messages", "transcript_entries", "transcript_heads"} {
		key := "session_id"
		if table == "sessions" {
			key = "id"
		}
		if err = conn.QueryRowContext(ctx, "SELECT count(*) FROM "+table+" WHERE "+key+"=?", columns.ID).Scan(&n); err != nil || n != 0 {
			t.Fatalf("retained %s: %d %v", table, n, err)
		}
	}
	current, err := live.Get(columns.ID)
	if err != nil || !metadataPresent(current, "workspace") {
		t.Fatalf("draft not retained: %v %v", current, err)
	}
	rename, err := DecodeTaskMetadataEdit(json.RawMessage(`{"type":"rename","title":"ephemeral"}`))
	if err != nil {
		t.Fatal(err)
	}
	next, err := PlanTaskMetadataBatch(TaskMetadataContext{Sessions: []map[string]json.RawMessage{current}, Now: func() uint64 { return 11 }}, []TaskMetadataUpdate{{SessionID: columns.ID, Edit: rename}})
	if err != nil {
		t.Fatal(err)
	}
	nextColumns, err := TaskMetadataColumns(newColumns, next.Sessions[0])
	if err != nil {
		t.Fatal(err)
	}
	if err = live.ApplySessionUpdates(ctx, []LiveSessionChange{{Expected: current, Candidate: next.Sessions[0], Columns: nextColumns}}); err != nil {
		t.Fatal(err)
	}
	if got, _ := live.Get(columns.ID); string(got["title"]) != `"ephemeral"` {
		t.Fatalf("draft edit failed: %s", got["title"])
	}
	if err = conn.QueryRowContext(ctx, `SELECT count(*) FROM sessions WHERE id=?`, columns.ID).Scan(&n); err != nil || n != 0 {
		t.Fatalf("draft resurrected: %d %v", n, err)
	}
}
