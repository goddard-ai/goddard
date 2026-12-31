//go:build darwin || linux

package boss

import (
	"encoding/json"
	"os"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestBossPlanEdits(t *testing.T) {
	root, ctx := t.TempDir(), t.Context()
	owner, err := storage.OpenDataDirectoryOwner(root, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer owner.Close()
	db, err := owner.OpenApplicationDatabase(ctx, os.DirFS("../../../db/migrations"))
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	gate, err := NewPromptAuthorityGate(owner)
	if err != nil {
		t.Fatal(err)
	}
	const id = "10000000-0000-4000-8000-000000000002"
	const original = `{"revision":10,"identity":{"id":"10000000-0000-4000-8000-000000000001"},"employees":[],"planning":[{"id":"20000000-0000-4000-8000-000000000001","sessionId":"30000000-0000-4000-8000-000000000001","planFile":"plans/demo.md","finalizedAt":9,"items":[{"id":"` + id + `","title":"old","state":"done"}]}]}`
	if _, err := SaveSnapshot(ctx, db, nil, json.RawMessage(original)); err != nil {
		t.Fatal(err)
	}
	type transition struct {
		Actor, State, Outcome string
		At                    int64
	}
	type item struct {
		ID, State, Title string
		History          []transition
	}
	type plan struct {
		Items   []item
		Outcome string
		History []transition
	}
	edit := func(caller, body string, success bool) plan {
		t.Helper()
		before, rev, err := ReadSnapshot(ctx, db)
		if err != nil {
			t.Fatal(err)
		}
		var op planFields
		if err = json.Unmarshal([]byte(`{"plan":"demo.md",`+body+`}`), &op); err != nil {
			t.Fatal(err)
		}
		result, err := gate.EditPlan(ctx, db, caller, op)
		if (err == nil) != success {
			t.Fatal(body, err)
		}
		after, next, err := ReadSnapshot(ctx, db)
		if err != nil {
			t.Fatal(err)
		}
		if !success {
			if next != rev || string(before) != string(after) {
				t.Fatal("failed edit mutated state")
			}
			return plan{}
		}
		var doc struct{ Planning []plan }
		if json.Unmarshal(result, &doc) != nil || len(doc.Planning) != 1 || next <= rev {
			t.Fatal("missing changed plan")
		}
		return doc.Planning[0]
	}
	const add = `"type":"updatePlanItems","items":[{"title":"  new  "}]`
	edit("40000000-0000-4000-8000-000000000001", add, false)
	edit("", `"type":"updatePlanItems","items":[{"title":" " }]`, false)
	edit("", `"type":"updatePlanItems","items":[{"title":"a","id":"`+id+`"},{"title":"b","id":"`+id+`"}]`, false)
	p := edit("", add, true)
	if len(p.Items) != 2 || p.Items[0].Title != "new" || p.Items[0].State != "toDo" || p.Items[0].ID == "" || p.Items[1].State != "dropped" || p.Items[1].History[0].Actor != "user" {
		t.Fatal(p)
	}
	const reopen = `"type":"setPlanItemState","item":"` + id + `","state":"toDo"`
	edit("", reopen, true)
	p = edit("", reopen, true)
	if len(p.Items[1].History) != 2 {
		t.Fatal(p)
	}
	const closePlan = `"type":"setPlanOutcome","outcome":"completed"`
	edit("", closePlan, true)
	edit("", closePlan, false)
	edit("", add, false)
	edit("", reopen, false)
	edit("", `"type":"setPlanOutcome","outcome":"abandoned"`, false)
	p = edit("", `"type":"setPlanOutcome","outcome":"approved"`, true)
	if p.Outcome != "approved" || len(p.History) != 2 || p.History[0].Outcome != "completed" || p.History[1].At == 0 {
		t.Fatal(p)
	}
}
