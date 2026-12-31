//go:build darwin || linux

package boss

import (
	"encoding/json"
	"os"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestCounselRecommendationHistory(t *testing.T) {
	ctx := t.Context()
	owner, err := storage.OpenDataDirectoryOwner(t.TempDir(), nil)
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
	const source = "10000000-0000-4000-8000-000000000002"
	const task = "10000000-0000-4000-8000-000000000003"
	const sent = "10000000-0000-4000-8000-000000000004"
	const project = "10000000-0000-4000-8000-000000000005"
	if _, err = db.Exec(`INSERT INTO projects(id,name,path,position,created_at) VALUES(?,'Test','/fixture',0,1)`, project); err != nil {
		t.Fatal(err)
	}
	if _, err = db.Exec(`INSERT INTO sessions(id,project_id,title,provider,status,created_at,updated_at) VALUES(?,?,'Source','codex','idle',1,2)`, source, project); err != nil {
		t.Fatal(err)
	}
	original := json.RawMessage(`{"revision":3,"identity":{"id":"` + project + `"},"counsel":{"sessionId":"` + task + `","revision":1,"recommendations":[{"id":"` + sent + `","revision":4,"status":"sent","instruction":"Sent","sources":[]}]}}`)
	if _, err = SaveSnapshot(ctx, db, nil, original); err != nil {
		t.Fatal(err)
	}
	type card struct {
		ID, Status, Instruction, CompletionEvidence string
		Revision                                    int
		Sources                                     []counselSource
	}
	apply := func(caller string, action map[string]any, ok bool) []card {
		t.Helper()
		raw, _ := json.Marshal(action)
		op, err := continuityObject(raw)
		if err != nil {
			t.Fatal(err)
		}
		_, before, err := ReadSnapshot(ctx, db)
		if err != nil {
			t.Fatal(err)
		}
		_, err = gate.CounselRecommendation(ctx, db, caller, op, nil)
		if (err == nil) != ok {
			t.Fatalf("expected ok=%v: %v %s", ok, err, raw)
		}
		saved, after, err := ReadSnapshot(ctx, db)
		if err != nil || !ok && after != before {
			t.Fatalf("mutation on failure: %v %d %d", err, before, after)
		}
		var roster struct {
			Counsel struct{ Recommendations []card }
		}
		if err = json.Unmarshal(saved, &roster); err != nil {
			t.Fatal(err)
		}
		return roster.Counsel.Recommendations
	}
	action := map[string]any{"type": "propose", "title": "Review", "reason": "Ready", "instruction": "  Review design  ", "sources": []string{source}}
	apply(source, action, false)
	for _, list := range [][]string{nil, {task}, {source, source}, {project}} {
		action["sources"] = list
		apply(task, action, false)
	}
	action["sources"] = []string{source}
	first := apply(task, action, true)
	if len(first) != 2 || first[1].Sources[0].UpdatedAt != 2 || first[1].Instruction != "Review design" {
		t.Fatal(first)
	}
	_, before, _ := ReadSnapshot(ctx, db)
	apply("", action, true)
	if _, after, err := ReadSnapshot(ctx, db); err != nil || before != after {
		t.Fatal("duplicate changed revision")
	}
	if _, err = db.Exec("UPDATE sessions SET updated_at=3 WHERE id=?", source); err != nil {
		t.Fatal(err)
	}
	if cards := apply(task, action, true); len(cards) != 3 || cards[2].Sources[0].UpdatedAt != 3 {
		t.Fatal(cards)
	}
	action["instruction"] = "Different"
	apply(task, action, true)
	action["instruction"] = "Fourth"
	apply(task, action, false)
	action["replaces"] = first[1].ID
	cards := apply(task, action, true)
	if len(cards) != 5 || cards[1].Status != "dismissed" || cards[1].Revision != 2 || cards[4].Status != "proposed" {
		t.Fatal(cards)
	}
	apply(task, action, false)
	complete := map[string]any{"type": "complete", "id": sent, "expectedRevision": 3, "evidence": "  Verified  "}
	apply(task, complete, false)
	complete["expectedRevision"] = 4
	cards = apply(task, complete, true)
	if cards[0].CompletionEvidence != "Verified" || cards[0].Status != "completed" || cards[0].Revision != 5 {
		t.Fatal(cards)
	}
	complete["expectedRevision"] = 5
	apply(task, complete, false)
}
