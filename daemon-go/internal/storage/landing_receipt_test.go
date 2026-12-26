package storage

import (
	"encoding/json"
	"path/filepath"
	"strings"
	"testing"
)

func TestLandingReceiptSettlesAndRejectsRetiredHistory(t *testing.T) {
	ctx := t.Context()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	columns := SessionColumns{ID: liveTestID, ProjectID: "00000000-0000-4000-8000-000000000002", Title: "task", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2}
	fields, err := ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(fields, "detail_loaded")
	fields["messages"] = []any{map[string]any{"id": "00000000-0000-4000-8000-000000000003", "role": "user", "content": "initial", "created_at": 3, "streaming": false}}
	encoded, _ := json.Marshal(fields)
	var initial sessionFields
	if err := json.Unmarshal(encoded, &initial); err != nil {
		t.Fatal(err)
	}
	create, err := PrepareIndexedNewSessionWrite(columns, initial)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err := create.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	live, err := LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	progress := json.RawMessage(`{"id":"00000000-0000-4000-8000-000000000004","role":"system","content":"Requesting landing","created_at":4,"streaming":false}`)
	completed := json.RawMessage(`{"id":"00000000-0000-4000-8000-000000000004","role":"system","content":"Landed on dev","created_at":5,"streaming":false,"notice":{"type":"landed","base":"dev","ahead":1,"commits":[]}}`)
	save := func(generation uint64, receipt json.RawMessage, settled bool) {
		t.Helper()
		if err := live.SaveLandingReceipt(ctx, columns.ID, generation, receipt, settled); err != nil {
			t.Fatal(err)
		}
	}
	save(0, completed, true)
	save(1, progress, false)
	save(0, progress, false)
	save(0, completed, true)
	save(0, progress, false)
	save(0, progress, true)
	reloaded, err := LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	got, _, err := reloaded.BeginSessionUpdate(ctx, columns.ID)
	if err != nil {
		t.Fatal(err)
	}
	rows, err := savedObjects(got, "messages")
	if err != nil || len(rows) != 2 || metadataString(rows[1], "content") != "Landed on dev" ||
		string(rows[1]["created_at"]) != "4" || !strings.Contains(string(rows[1]["notice"]), `"landed"`) {
		t.Fatalf("unexpected saved receipt: %s", got["messages"])
	}
	if err := preserveSettledLandingReceipts(got, initial); err != nil || !strings.Contains(string(initial["messages"]), "Landed on dev") {
		t.Fatal("a stale desktop save discarded the terminal receipt")
	}
}
