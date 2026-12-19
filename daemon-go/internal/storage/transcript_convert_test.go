package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"sync"
	"testing"
)

func TestConvertTranscriptIsAtomicAndConcurrent(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	columns := SessionColumns{ID: "00000000-0000-4000-8000-000000000001", ProjectID: "00000000-0000-4000-8000-000000000002", Title: "task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
	session, err := ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	session["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "hello", "created_at": 3, "streaming": false}}
	raw, _ := json.Marshal(session)
	var fields map[string]json.RawMessage
	_ = json.Unmarshal(raw, &fields)
	write, err := PrepareNewSessionWrite(columns, fields)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = write.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	req := TranscriptWindowRequest{SessionID: columns.ID, Target: TranscriptWindowTarget{Kind: "latest"}}
	if page, err := ReadTranscriptWindow(ctx, conn, req); err != nil || page != nil {
		t.Fatalf("unindexed session should require conversion: %v", err)
	}
	if _, err = conn.ExecContext(ctx, `CREATE TRIGGER fail_convert BEFORE INSERT ON transcript_heads BEGIN SELECT RAISE(ABORT,'index failure'); END`); err != nil {
		t.Fatal(err)
	}
	conn.Close()
	if ok, err := ConvertTranscript(ctx, db, columns.ID); err == nil || ok {
		t.Fatalf("expected failed conversion: %v %v", ok, err)
	}
	var count int
	if err := db.QueryRowContext(ctx, `SELECT count(*) FROM transcript_entries`).Scan(&count); err != nil || count != 0 {
		t.Fatalf("partial conversion: %d %v", count, err)
	}
	if _, err := db.ExecContext(ctx, "DROP TRIGGER fail_convert"); err != nil {
		t.Fatal(err)
	}
	var wg sync.WaitGroup
	errs := make(chan error, 2)
	for i := 0; i < 2; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			ok, err := ConvertTranscript(ctx, db, columns.ID)
			if err == nil && !ok {
				err = errorsForTest("session not converted")
			}
			errs <- err
		}()
	}
	wg.Wait()
	close(errs)
	for err := range errs {
		if err != nil {
			t.Fatal(err)
		}
	}
	var revision, entries int
	if err := db.QueryRowContext(ctx, `SELECT revision,entry_count FROM transcript_heads WHERE session_id=?`, columns.ID).Scan(&revision, &entries); err != nil || revision != 1 || entries != 1 {
		t.Fatalf("conversion head %d/%d: %v", revision, entries, err)
	}
	reader, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer reader.Close()
	page, err := ReadTranscriptWindow(ctx, reader, req)
	if err != nil || page == nil || len(page.Entries) != 1 || page.Entries[0].Data.Message["content"] != "hello" {
		t.Fatalf("converted window lost the legacy message: %v", err)
	}
}

type errorsForTest string

func (e errorsForTest) Error() string { return string(e) }
