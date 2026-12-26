package backend

import (
	"database/sql"
	"encoding/json"
	"os"
	"path/filepath"
	"testing"

	_ "github.com/mattn/go-sqlite3"
)

func TestRecoverAutomationRunsUsesSavedTurnWithoutRedispatch(t *testing.T) {
	ctx := t.Context()
	db, err := sql.Open("sqlite3", ":memory:")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	if _, err := db.ExecContext(ctx, `
		CREATE TABLE session_details(session_id TEXT,data TEXT);
		CREATE TABLE messages(session_id TEXT,turn_id TEXT,id TEXT,role TEXT);
		INSERT INTO session_details VALUES('task','{"turns":[{"id":"finished","status":"completed","completed_at":123}]}');
		INSERT INTO messages VALUES('task','finished','human','user');`); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(t.TempDir(), "automations.json")
	raw := []byte(`{"automations":[{"id":"automation"}],"runs":[
		{"id":"interrupted","automationId":"automation","trigger":"webhook","status":"pending","sessionId":"absent","messageId":"missing","turnId":"missing"},
		{"id":"saved","automationId":"automation","trigger":"manual","status":"running","sessionId":"task","messageId":"human","turnId":"finished","precheck":{"passed":true}}
	]}`)
	if err := os.WriteFile(path, raw, 0600); err != nil {
		t.Fatal(err)
	}
	b := AutomationReads{Path: path}
	if err := b.RecoverRuns(ctx, db); err != nil {
		t.Fatal(err)
	}
	doc, err := b.Read()
	if err != nil {
		t.Fatal(err)
	}
	var runs []struct {
		ID, Status, RefusalKey string
		FinishedAt             int64
		Precheck               *struct{ Passed bool }
	}
	snapshot, err := json.Marshal(doc.Runs)
	if err != nil {
		t.Fatal(err)
	}
	if err := json.Unmarshal(snapshot, &runs); err != nil {
		t.Fatal(err)
	}
	if len(runs) != 2 || runs[0].Status != "failed" || runs[0].RefusalKey != "restart:interrupted" ||
		runs[1].Status != "completed" || runs[1].FinishedAt != 123 || runs[1].Precheck == nil || !runs[1].Precheck.Passed {
		t.Fatalf("unexpected recovered runs: %+v", runs)
	}
}
