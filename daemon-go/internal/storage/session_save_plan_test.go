package storage

import (
	"context"
	"encoding/json"
	"path/filepath"
	"reflect"
	"testing"
)

func TestPlanSessionSavesAndCommit(t *testing.T) {
	ctx := context.Background()
	db, conn := sqliteConn(t, filepath.Join(t.TempDir(), "app.db"))
	defer db.Close()
	defer conn.Close()
	if _, err := ApplyMigrations(ctx, conn, repositoryMigrations(t)); err != nil {
		t.Fatal(err)
	}
	const project = "00000000-0000-4000-8000-000000000001"
	const oldID = "00000000-0000-4000-8000-000000000002"
	const newID = "00000000-0000-4000-8000-000000000003"
	const removedID = "00000000-0000-4000-8000-000000000004"
	if _, err := conn.ExecContext(ctx, `INSERT INTO projects(id,name,path,position,created_at) VALUES(?,?,?,0,1)`, project, "project", "/p"); err != nil {
		t.Fatal(err)
	}
	old := sessionSaveFields(`{"id":"` + oldID + `","project_id":"` + project + `","title":"old","provider":"codex","runtime_mode":"ask","status":"idle","created_at":1,"updated_at":2,"messages":[{"id":"00000000-0000-4000-8000-000000000005","role":"user","content":"prefix","created_at":1,"streaming":false}],"turns":[],"transcript_blocks":[]}`)
	initial, err := prepareNewSessionSave(old)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = initial.write.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	live, err := LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	snapshot, _, err := live.BeginSessionUpdate(ctx, oldID)
	if err != nil {
		t.Fatal(err)
	}
	messages, err := savedObjects(snapshot, "messages")
	if err != nil {
		t.Fatal(err)
	}
	signature, err := savedDetailPrefixSignature(messages, nil)
	if err != nil {
		t.Fatal(err)
	}
	tail := cloneSession(snapshot)
	tail["updated_at"] = json.RawMessage(`3`)
	tail["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000006","role":"assistant","content":"suffix","created_at":2,"streaming":false}]`)
	duplicate := sessionListProjection(snapshot)
	duplicate["updated_at"] = json.RawMessage(`4`)
	duplicate["title"] = json.RawMessage(`"renamed"`)
	created := cloneSession(snapshot)
	created["id"] = json.RawMessage(`"` + newID + `"`)
	created["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000007","role":"user","content":"new","created_at":3,"streaming":false}]`)
	removed := cloneSession(created)
	removed["id"] = json.RawMessage(`"` + removedID + `"`)
	input := &SessionSaveInput{Sessions: []map[string]json.RawMessage{tail, duplicate, created, removed}, Tails: []SessionSaveTail{{SessionID: oldID, MessagesFrom: 1, PrefixSignature: signature}}}
	plan, err := planSessionSaves(input, map[string]sessionFields{oldID: snapshot}, nil, nil, map[string]struct{}{removedID: {}})
	if err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(plan.savedIDs, []string{oldID, oldID, newID}) || len(plan.changes) != 1 || len(plan.created) != 1 {
		t.Fatalf("unexpected plan: %+v", plan)
	}
	joined, err := savedObjects(plan.changes[0].Candidate, "messages")
	if err != nil || len(joined) != 2 || metadataString(joined[1], "content") != "suffix" || metadataString(plan.changes[0].Candidate, "title") != "renamed" {
		t.Fatalf("duplicate merge: %+v %v", plan.changes[0].Candidate, err)
	}
	if metadataString(snapshot, "title") != "old" || len(messages) != 1 {
		t.Fatal("planner mutated snapshot")
	}
	projects, _ := live.CatalogSnapshot()
	projectPlan, err := prepareProjectSave(projects, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	commit := &taskStateCommit{expectedProjects: projects, projects: projectPlan, created: plan.created}
	if err := live.commitTaskStateChanges(ctx, plan.changes, nil, commit); err != nil {
		t.Fatal(err)
	}
	actual, _ := live.Get(oldID)
	joined, err = savedObjects(actual, "messages")
	if err != nil || len(joined) != 2 || metadataString(actual, "title") != "renamed" {
		t.Fatalf("committed session: %+v %v", actual, err)
	}
	if actual, _ := live.Get(newID); actual == nil {
		t.Fatal("new session not committed")
	}
	if actual, _ := live.Get(removedID); actual != nil {
		t.Fatal("removed session resurrected")
	}
}

func TestPlanSessionSavesHydratesOnlyAfterTailSelection(t *testing.T) {
	const id = "00000000-0000-4000-8000-000000000001"
	const project = "00000000-0000-4000-8000-000000000002"
	cold := sessionSaveFields(`{"id":"` + id + `","project_id":"` + project + `","title":"old","provider":"codex","runtime_mode":"ask","status":"idle","created_at":1,"updated_at":2,"detail_loaded":false,"messages":[],"turns":[],"transcript_blocks":[]}`)
	full := cloneSession(cold)
	delete(full, "detail_loaded")
	full["updated_at"] = json.RawMessage(`4`)
	full["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000003","role":"user","content":"replacement","created_at":4,"streaming":false}]`)
	input := &SessionSaveInput{Sessions: []map[string]json.RawMessage{full}, Tails: []SessionSaveTail{{SessionID: id, PrefixSignature: 1}}}
	stored := cloneSession(cold)
	delete(stored, "detail_loaded")
	stored["messages"] = json.RawMessage(`[{"id":"00000000-0000-4000-8000-000000000004","role":"user","content":"stored","created_at":9007199254740993,"streaming":false}]`)
	updatedCold := cloneSession(cold)
	updatedCold["title"] = json.RawMessage(`"renamed"`)
	hydrated, err := hydrateSessionSaveSnapshot(updatedCold, stored)
	if err != nil || metadataString(hydrated, "title") != "renamed" {
		t.Fatalf("hydration lost list updates: %+v %v", hydrated, err)
	}
	storedRows, err := savedObjects(hydrated, "messages")
	if err != nil || len(storedRows) != 1 || string(storedRows[0]["created_at"]) != "9007199254740993" {
		t.Fatalf("hydration changed message timestamp: %v %v", storedRows, err)
	}
	calls := 0
	plan, err := planSessionSavesWithHydration(input, map[string]sessionFields{id: cold}, nil, nil, nil, func(current sessionFields) (sessionFields, error) {
		calls++
		if sessionDetailLoaded(current) {
			t.Fatal("loaded before splice")
		}
		return hydrateSessionSaveSnapshot(current, stored)
	})
	if err != nil || calls != 1 || len(plan.changes) != 1 {
		t.Fatalf("plan: %+v calls=%d error=%v", plan, calls, err)
	}
	rows, err := savedObjects(plan.changes[0].Candidate, "messages")
	if err != nil || len(rows) != 1 || metadataString(rows[0], "content") != "replacement" {
		t.Fatalf("cold tail: %v %v", rows, err)
	}
	input.Tails[0].MessagesFrom = 1
	calls = 0
	rejected, err := planSessionSavesWithHydration(input, map[string]sessionFields{id: cold}, nil, nil, nil, func(current sessionFields) (sessionFields, error) {
		calls++
		return current, nil
	})
	if err != nil || calls != 0 || len(rejected.changes) != 1 || sessionDetailLoaded(rejected.changes[0].Candidate) {
		t.Fatalf("unverified prefix hydrated or replaced detail: %+v calls=%d error=%v", rejected, calls, err)
	}
	input.Tails[0].MessagesFrom = 0
	if _, err := planSessionSavesWithHydration(input, map[string]sessionFields{id: cold}, nil, nil, nil, func(current sessionFields) (sessionFields, error) {
		current["id"] = json.RawMessage(`"00000000-0000-4000-8000-000000000099"`)
		delete(current, "detail_loaded")
		return current, nil
	}); err == nil {
		t.Fatal("accepted hydration for another session")
	}
}
