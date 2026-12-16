package storage

import (
	"context"
	"path/filepath"
	"testing"
)

func TestLoadDetailRowsReadsMessagesAndExternalText(t *testing.T) {
	root := t.TempDir()
	seedProjectDatabase(t, root)
	_, conn := sqliteConn(t, filepath.Join(root, "app.db"))
	ctx := context.Background()
	const session = "00000000-0000-4000-8000-000000000001"
	const embedded = "00000000-0000-4000-8000-000000000002"
	if _, err := conn.ExecContext(ctx, `INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at,history_generation) VALUES(?,?,?,?,?,?,?,?)`, session, "67e55044-10b1-426f-9247-bb680e5fe0c8", "task", "codex", "idle", 1, 2, 3); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO session_details(session_id,data,tool_text_fields) VALUES(?,?,?)`, session, `{"id":"`+embedded+`","history_generation":3}`, 1); err != nil {
		t.Fatal(err)
	}
	for _, row := range []struct {
		id, content string
		position    int
	}{{"first", "before", 1}, {"second", "after", 2}} {
		if _, err := conn.ExecContext(ctx, `INSERT INTO messages(id,session_id,position,role,content,created_at,streaming) VALUES(?,?,?,?,?,?,?)`, row.id, session, row.position, "user", row.content, 10, 0); err != nil {
			t.Fatal(err)
		}
	}
	// An invalid SQLite storage type is skipped rather than coerced into text.
	if _, err := conn.ExecContext(ctx, `INSERT INTO messages(id,session_id,position,role,content,created_at,streaming) VALUES(?,?,?, ?,X'FF',?,?)`, "bad", session, 0, "user", 10, 0); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, `INSERT INTO transcript_payloads(session_id,entry_id,field,revision,fingerprint,bytes,content) VALUES(?,?,?,?,?,?,?)`, embedded, "activity", "output", 1, 0, 6, []byte("result")); err != nil {
		t.Fatal(err)
	}
	got, err := LoadDetailRows(ctx, conn, session)
	if err != nil || got == nil {
		t.Fatalf("detail: %+v %v", got, err)
	}
	if got.HistoryGeneration != 3 || got.ToolTextFields != 1 || len(got.Messages) != 2 || got.Messages[0].Content != "before" || got.Messages[1].Content != "after" || len(got.ToolText) != 1 || got.ToolText[0].Content != "result" {
		t.Fatalf("unexpected detail rows: %+v", got)
	}
	missing, err := LoadDetailRows(ctx, conn, "00000000-0000-4000-8000-000000000003")
	if err != nil || missing != nil {
		t.Fatalf("missing detail: %+v %v", missing, err)
	}
}
