package storage

import (
	"encoding/json"
	"path/filepath"
	"testing"
	"time"
)

func TestWorkspaceLandingMarksOnlyMatchingTasksWithoutChangingTranscript(t *testing.T) {
	ctx := t.Context()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	const sibling = "10000000-0000-4000-8000-000000000002"
	const unrelated = "10000000-0000-4000-8000-000000000003"
	worktree := `{"kind":"worktree","path":"/fixture/source","name":"source"}`
	other := `{"kind":"worktree","path":"/fixture/other","name":"other"}`
	for id, workspace := range map[string]*string{liveTestID: &worktree, sibling: &worktree, unrelated: &other} {
		columns := SessionColumns{
			ID: id, ProjectID: "20000000-0000-4000-8000-000000000001", Title: "Task",
			Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2, Workspace: workspace,
		}
		projection, err := ProjectSession(columns)
		if err != nil {
			t.Fatal(err)
		}
		delete(projection, "detail_loaded")
		projection["messages"] = []any{map[string]any{
			"id": id, "role": "user", "content": "transcript",
			"created_at": 2, "streaming": false,
		}}
		encoded, _ := json.Marshal(projection)
		var fields sessionFields
		if err := json.Unmarshal(encoded, &fields); err != nil {
			t.Fatal(err)
		}
		prepared, err := PrepareIndexedNewSessionWrite(columns, fields)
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
	}
	live, err := LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	when := time.Unix(9, 0)
	record := func(outcome string, want bool) {
		t.Helper()
		changed, err := live.RecordWorkspaceLanding(ctx, liveTestID, "/fixture/source", outcome, when)
		if err != nil || changed != want {
			t.Fatalf("%s changed = %t, err = %v", outcome, changed, err)
		}
	}
	record("rebaseConflict", true)
	pending, err := live.Get(liveTestID)
	if err != nil {
		t.Fatal(err)
	}
	activity := decodeWorkActivity(string(pending["work_activity"]))
	if activity == nil || activity.LandConflict == nil || *activity.LandConflict != "pending" || saveNonNull(pending["landed_at"]) {
		t.Fatal("a rebase conflict did not record pending work")
	}
	record("landed", true)
	record("alreadyLanded", false)
	reloaded, err := LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	for _, id := range []string{liveTestID, sibling, unrelated} {
		snapshot, _, err := reloaded.BeginSessionUpdate(ctx, id)
		if err != nil {
			t.Fatal(err)
		}
		rows, err := savedObjects(snapshot, "messages")
		if err != nil || len(rows) != 1 || metadataString(rows[0], "content") != "transcript" ||
			metadataString(snapshot, "status") != "idle" || string(snapshot["updated_at"]) != "2" {
			t.Fatal("landing changed unrelated task state")
		}
		if (id != unrelated) != saveNonNull(snapshot["landed_at"]) {
			t.Fatal("landing marked the wrong checkout")
		}
		got := decodeWorkActivity(string(snapshot["work_activity"]))
		if id == liveTestID {
			if got == nil || !got.Landed || got.At != 9001 || got.LandConflict != nil {
				t.Fatal("landing did not settle conflict activity monotonically")
			}
		} else if got != nil {
			t.Fatal("landing changed another task's activity")
		}
	}
}
