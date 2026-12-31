//go:build darwin || linux

package boss

import (
	"encoding/json"
	"os"
	"strings"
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
		result, err := gate.EditRoster(ctx, db, caller, op, nil)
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

func TestBossOutcomeEdits(t *testing.T) {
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
	const planID = "20000000-0000-4000-8000-000000000001"
	fresh := func() (json.RawMessage, error) {
		return json.RawMessage(`{"revision":1,"identity":{"id":"10000000-0000-4000-8000-000000000001"},"employees":[],"planning":[{"id":"` + planID + `","sessionId":"30000000-0000-4000-8000-000000000001","planFile":"plans/demo.md","finalizedAt":9},{"id":"20000000-0000-4000-8000-000000000002","sessionId":"30000000-0000-4000-8000-000000000002","planFile":"plans/draft.md"}]}`), nil
	}
	type outcome struct {
		ID, Outcome, State, PlanID, SuccessCriteria string
		Waiting                                     *struct {
			Type, Note     string
			RecordedAt, At uint64
		}
		SnoozedUntil   *uint64
		LastActivityAt uint64
	}
	run := func(body string, ok bool) outcome {
		t.Helper()
		var op planFields
		if err := json.Unmarshal([]byte(body), &op); err != nil {
			t.Fatal(err)
		}
		result, err := gate.EditRoster(ctx, db, "", op, fresh)
		if (err == nil) != ok {
			t.Fatal(body, err)
		}
		if !ok {
			return outcome{}
		}
		var state struct{ Outcomes []outcome }
		if json.Unmarshal(result, &state) != nil || len(state.Outcomes) != 1 {
			t.Fatal(string(result))
		}
		return state.Outcomes[0]
	}
	run(`{"type":"createOutcome","outcome":" "}`, false)
	row := run(`{"type":"createOutcome","outcome":" ship ","successCriteria":" tested "}`, true)
	if row.State != "open" || row.Outcome != "ship" || row.SuccessCriteria != "tested" || row.ID == "" {
		t.Fatal(row)
	}
	ref := `{"outcome":"` + row.ID + `","type":`
	run(ref+`"attachPlan","plan":"draft.md"}`, false)
	row = run(ref+`"attachPlan","plan":"demo.md"}`, true)
	if row.PlanID != planID || row.State != "open" {
		t.Fatal(row)
	}
	wait := ref + `"setOutcomeWaiting",`
	row = run(wait+`"waiting":{"type":"dependency","note":"test","recordedAt":1},"snoozedUntil":23}`, true)
	if row.Waiting == nil || row.Waiting.RecordedAt == 1 || row.Waiting.RecordedAt != row.LastActivityAt || row.Waiting.Note != "test" || row.SnoozedUntil == nil || *row.SnoozedUntil != 23 {
		t.Fatal(row)
	}
	run(wait+`"waiting":{"type":"until","at":-1}}`, false)
	row = run(wait+`"waiting":{"type":"until","at":99}}`, true)
	if row.Waiting == nil || row.Waiting.At != 99 || row.SnoozedUntil != nil {
		t.Fatal(row)
	}
	row = run(wait+`"waiting":null,"snoozedUntil":null}`, true)
	if row.Waiting != nil || row.SnoozedUntil != nil || row.PlanID != planID || row.State != "open" {
		t.Fatal(row)
	}
}

func TestBossOutcomeTransitions(t *testing.T) {
	const id = "20000000-0000-4000-8000-000000000001"
	const queued = "20000000-0000-4000-8000-000000000002"
	const active = "20000000-0000-4000-8000-000000000003"
	const retired = "20000000-0000-4000-8000-000000000004"
	const first = "20000000-0000-4000-8000-000000000005"
	const second = "20000000-0000-4000-8000-000000000006"
	const initial = `{"outcomes":[{"id":"` + id + `","state":"open","handoffs":[{"id":"` + first + `"},{"id":"` + second + `"}]}],
 "employees":[{"sessionId":"` + queued + `","assignment":{"outcomeId":"` + id + `"},"state":"queued","ticket":{"generation":1}},
 {"sessionId":"` + active + `","assignment":{"outcomeId":"` + id + `"},"state":"working"}],
 "retiredEmployees":[{"sessionId":"` + retired + `","assignment":{"outcomeId":"` + id + `"}}],
 "chains":[{"request":{"outcomeId":"` + id + `"},"finisherReserved":true}]}`
	run := func(raw, command string, ok bool) string {
		t.Helper()
		var state, op planFields
		if err := json.Unmarshal([]byte(raw), &state); err != nil {
			t.Fatal(err)
		}
		if err := json.Unmarshal([]byte(`{"outcome":"`+id+`",`+command+`}`), &op); err != nil {
			t.Fatal(err)
		}
		kind, _ := continuityRequired[string](op, "type")
		err := editOutcome(state, op, kind, "boss", 77)
		if (err == nil) != ok {
			t.Fatal(command, err)
		}
		data, err := json.Marshal(state)
		if err != nil {
			t.Fatal(err)
		}
		return string(data)
	}
	const complete = `"type":"setOutcomeState","state":"completed","evidence":"done"`
	const decision = `"type":"resolveHandoff","handoff":"`
	const dismiss = `","decision":{"type":"dismiss"}`
	const finish = `","decision":{"type":"completeOutcome","evidence":" tested "}`
	run(initial, complete, false)
	run(initial, decision+first+finish, false)
	run(initial, decision+first+`","decision":{"type":"assign","assignment":"`+second+`"}`, false)
	partial := run(initial, decision+first+`","decision":{"type":"assign","assignment":"`+retired+`"}`, true)
	run(partial, decision+first+dismiss, false)
	settled := run(partial, decision+second+dismiss, true)
	run(settled, `"type":"setOutcomeState","state":"completed","evidence":"  "`, false)
	type result struct {
		Employees []struct {
			Cancelled bool
			State     string
		}
		Outcomes []struct {
			State, Evidence string
			CompletedAt     uint64
			History         []struct{ Actor string }
		}
		Chains []struct{ FinisherReserved bool }
	}
	check := func(raw string) result {
		t.Helper()
		var doc result
		if err := json.Unmarshal([]byte(raw), &doc); err != nil {
			t.Fatal(err)
		}
		if !doc.Employees[0].Cancelled || doc.Outcomes[0].History[0].Actor != "boss" {
			t.Fatal(doc)
		}
		return doc
	}
	for _, raw := range []string{run(partial, decision+second+finish, true), run(settled, complete, true)} {
		doc := check(raw)
		if doc.Employees[1].Cancelled || doc.Outcomes[0].CompletedAt != 77 || doc.Outcomes[0].State != "completed" || doc.Outcomes[0].Evidence == "" {
			t.Fatal(doc)
		}
	}
	cancelled := run(initial, `"type":"setOutcomeState","state":"cancelled"`, true)
	doc := check(cancelled)
	if !doc.Employees[1].Cancelled || doc.Employees[1].State != "finishing" || doc.Chains[0].FinisherReserved {
		t.Fatal(doc)
	}
	run(cancelled, decision+second+dismiss, false)
	run(cancelled, complete, false)
	reopened := check(run(cancelled, `"type":"setOutcomeState","state":"open"`, true))
	if reopened.Outcomes[0].State != "open" || len(reopened.Outcomes[0].History) != 2 {
		t.Fatal(reopened)
	}
}

func TestBossIdentityEdits(t *testing.T) {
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
	const employee = "20000000-0000-4000-8000-000000000001"
	const original = `{"revision":1,"identity":{"id":"10000000-0000-4000-8000-000000000001","name":"Ada","avatarSeed":"keep"},"counsel":{"identity":{"name":"Robin"}},"employees":[{"sessionId":"` + employee + `","identity":{"name":"Kim","avatarSeed":"change"}}],"retiredEmployees":[{"sessionId":"30000000-0000-4000-8000-000000000001","identity":{"name":"Ren","avatarSeed":"old"}}]}`
	if _, err := SaveSnapshot(ctx, db, nil, json.RawMessage(original)); err != nil {
		t.Fatal(err)
	}
	edit := func(body string, ok bool) {
		t.Helper()
		var op planFields
		if err := json.Unmarshal([]byte(body), &op); err != nil {
			t.Fatal(err)
		}
		if _, err := gate.EditRoster(ctx, db, "", op, nil); (err == nil) != ok {
			t.Fatal(body, err)
		}
	}
	for _, name := range []string{" kIm ", "REN", "Robin", " "} {
		edit(`{"type":"rename","name":"`+name+`"}`, false)
	}
	edit(`{"type":"renameEmployee","sessionId":"`+employee+`","name":"ada"}`, false)
	edit(`{"type":"setAvatarStyle","avatarStyle":"invalid"}`, false)
	edit(`{"type":"setEmployeeIcon","sessionId":"`+employee+`","icon":"bot"}`, false)
	edit(`{"type":"setEmployeeIcon","sessionId":"`+employee+`","icon":"brain"}`, true)
	saved, _, err := ReadSnapshot(ctx, db)
	if err != nil || !strings.Contains(string(saved), `"icon":"brain"`) {
		t.Fatal(err, string(saved))
	}
	edit(`{"type":"setEmployeeIcon","sessionId":"`+employee+`","icon":null}`, true)
	edit(`{"type":"rename","name":" Zoe "}`, true)
	edit(`{"type":"renameEmployee","sessionId":"`+employee+`","name":" Lee "}`, true)
	edit(`{"type":"regenerateAvatar","sessionId":"`+employee+`"}`, true)
	edit(`{"type":"setAvatarStyle","avatarStyle":"blobby","sessionId":"`+employee+`"}`, true)
	raw, _, err := ReadSnapshot(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	s := string(raw)
	if strings.Count(s, `"avatarStyle":"gaze"`) != 3 || strings.Contains(s, "change") || strings.Contains(s, `"icon"`) {
		t.Fatal(s)
	}
	for _, want := range []string{`"revision":7`, `"name":"Zoe"`, `"name":"Lee"`, `"avatarSeed":"keep"`, `"avatarSeed":"old"`} {
		if !strings.Contains(s, want) {
			t.Fatal(s)
		}
	}
}

func TestCounselIdentity(t *testing.T) {
	state, err := continuityObject(json.RawMessage(`{"identity":{"name":"Atlas"},"employees":[{"identity":{"name":"Eve"}}],"retiredEmployees":[{"identity":{"name":"Remy"}}],"counsel":{"recommendations":[{"title":"Keep"}],"revision":8}}`))
	if err != nil {
		t.Fatal(err)
	}
	for _, name := range []string{" atlas ", "EVE", "remy", " "} {
		if err := editCounselIdentity(state, json.RawMessage(`{"type":"rename","name":"`+name+`"}`), ""); err == nil {
			t.Fatal(name)
		}
	}
	rename := json.RawMessage(`{"type":"rename","name":"  Nova  "}`)
	if err = editCounselIdentity(state, rename, "agent"); err == nil {
		t.Fatal("agent rename")
	}
	if err = editCounselIdentity(state, rename, ""); err != nil {
		t.Fatal(err)
	}
	var first, second struct {
		Identity        EmployeeIdentity
		Revision        uint64
		Recommendations []struct{ Title string }
	}
	if err = json.Unmarshal(state["counsel"], &first); err != nil {
		t.Fatal(err)
	}
	if first.Identity.ID == "" || first.Identity.AvatarSeed != first.Identity.ID || first.Identity.Name != "Nova" || first.Revision != 9 {
		t.Fatal(first)
	}
	if err = editCounselIdentity(state, json.RawMessage(`{"type":"regenerateAvatar"}`), ""); err != nil {
		t.Fatal(err)
	}
	if err = json.Unmarshal(state["counsel"], &second); err != nil {
		t.Fatal(err)
	}
	if second.Identity.ID != first.Identity.ID || second.Identity.Name != "Nova" || second.Identity.AvatarSeed == first.Identity.AvatarSeed || second.Revision != 10 || len(second.Recommendations) != 1 || second.Recommendations[0].Title != "Keep" {
		t.Fatal(second)
	}
}

func TestCounselRosterCommit(t *testing.T) {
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
	fresh := func() (json.RawMessage, error) {
		return json.RawMessage(`{"revision":0,"identity":{"name":"Atlas"},"employees":[],"retiredEmployees":[]}`), nil
	}
	op := planFields{"type": json.RawMessage(`"counsel"`), "action": json.RawMessage(`{"type":"rename","name":"Robin"}`)}
	if _, err = gate.EditRoster(ctx, db, "", op, fresh); err != nil {
		t.Fatal(err)
	}
	op["action"] = json.RawMessage(`{"type":"rename","name":"Atlas"}`)
	if _, err = gate.EditRoster(ctx, db, "", op, fresh); err == nil {
		t.Fatal("collision succeeded")
	}
	raw, _, err := ReadSnapshot(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	var doc struct {
		Revision int
		Counsel  struct {
			Identity EmployeeIdentity
			Revision int
		}
	}
	if err = json.Unmarshal(raw, &doc); err != nil || doc.Revision != 1 || doc.Counsel.Revision != 1 || doc.Counsel.Identity.Name != "Robin" {
		t.Fatalf("committed roster: %+v %v", doc, err)
	}
}
