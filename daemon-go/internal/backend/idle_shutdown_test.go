package backend

import (
	"database/sql"
	"os"
	"path/filepath"
	"testing"

	_ "github.com/mattn/go-sqlite3"
)

func TestReplacementIdle(t *testing.T) {
	db, err := sql.Open("sqlite3", ":memory:")
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	exec := func(query string) {
		t.Helper()
		if _, err := db.Exec(query); err != nil {
			t.Fatal(err)
		}
	}
	exec(`CREATE TABLE sessions(id TEXT,status TEXT);
CREATE TABLE session_details(session_id TEXT,data TEXT);
CREATE TABLE boss_records(collection TEXT,data TEXT);
WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<75)
INSERT INTO sessions SELECT i,'idle' FROM ids;
INSERT INTO session_details SELECT id,'{}' FROM sessions;`)
	runtime := &StableRuntimeBackend{}
	autos := &AutomationReads{Path: filepath.Join(t.TempDir(), "automations.json")}
	terminals := 0
	check := func(want bool) {
		t.Helper()
		if runtime.ReplacementIdle(t.Context(), db, autos, func() int { return terminals }) != want {
			t.Fatalf("expected idle=%t", want)
		}
	}
	check(true)
	terminals++
	check(false)
	terminals--
	exec("UPDATE sessions SET status='background' WHERE id='74'")
	check(false)
	exec(`UPDATE sessions SET status='idle';UPDATE session_details SET data='{"turns":[{"status":"running"}]}' WHERE session_id='74'`)
	check(false)
	exec(`UPDATE session_details SET data='{"queued_messages":[{}]}' WHERE session_id='74'`)
	check(false)
	exec(`UPDATE session_details SET data='{}';INSERT INTO boss_records VALUES('employees','{"state":"finishing"}')`)
	check(false)
	exec("DELETE FROM boss_records")
	check(true)
	for _, status := range []string{"pending", "running", "completed"} {
		if err := os.WriteFile(autos.Path, []byte(`{"runs":[{"status":"`+status+`"}]}`), 0600); err != nil {
			t.Fatal(err)
		}
		check(status == "completed")
	}
	exec("DROP TABLE session_details")
	check(false)
}
