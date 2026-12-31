//go:build darwin || linux

package boss

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestComposerRevivesRetiredEmployee(t *testing.T) {
	t.Run("retryPlanReview", func(t *testing.T) { testReviveEmployee(t, "retryPlanReview") })
	t.Run("resume", func(t *testing.T) { testReviveEmployee(t, "resume") })
	t.Run("composer", func(t *testing.T) { testReviveEmployee(t, "composer") })
	t.Run("control", func(t *testing.T) { testReviveEmployee(t, "control") })
}
func testReviveEmployee(t *testing.T, mode string) {
	control := mode == "control"
	ctx := t.Context()
	owner, err := storage.OpenDataDirectoryOwner(t.TempDir(), nil)
	if err != nil {
		t.Fatal(err)
	}
	defer owner.Close()
	migrations, err := filepath.Abs("../../../db/migrations")
	if err != nil {
		t.Fatal(err)
	}
	db, err := owner.OpenApplicationDatabase(ctx, os.DirFS(migrations))
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	const id = "20000000-0000-4000-8000-000000000001"
	const submission = "30000000-0000-4000-8000-000000000009"
	const parked = "30000000-0000-4000-8000-000000000002"
	const prior = "30000000-0000-4000-8000-000000000003"
	const persona = "10000000-0000-4000-8000-000000000002"
	const outcome = "40000000-0000-4000-8000-000000000002"
	archived := uint64(5)
	columns := storage.SessionColumns{ID: id, ProjectID: "00000000-0000-4000-8000-000000000002", Title: "retired", Provider: "codex", Status: "idle", CreatedAt: 1, UpdatedAt: 2, ArchivedAt: &archived, BossManaged: true}
	row, err := storage.ProjectSession(columns)
	if err != nil {
		t.Fatal(err)
	}
	delete(row, "detail_loaded")
	row["messages"] = []any{map[string]any{"id": prior, "role": "user", "content": "prior", "created_at": 1, "streaming": false}}
	row["queued_messages"] = []any{map[string]any{"id": parked, "content": "parked", "created_at": 2, "source": map[string]any{"agent": map[string]string{"sentBy": prior}}}}
	encoded, _ := json.Marshal(row)
	fields, err := continuityObject(encoded)
	if err != nil {
		t.Fatal(err)
	}
	write, err := storage.PrepareIndexedNewSessionWrite(columns, fields)
	if err != nil {
		t.Fatal(err)
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		t.Fatal(err)
	}
	if err = write.Write(ctx, conn); err != nil {
		t.Fatal(err)
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	state := json.RawMessage(`{"revision":3,"nextSequence":8,"identity":{"id":"10000000-0000-4000-8000-000000000001"},
 "employeePersonaId":"` + persona + `","personas":[{"id":"` + persona + `"}],
 "employees":[],"retiredEmployees":[{"sessionId":"` + id + `","supervisorId":"` + prior + `","state":"expired","expired":true,"expiredAt":5,"expiry":{"cause":"unansweredAsk","pendingQuestion":"Use which branch?"},"bossAuthority":true,"identity":{"name":"employee"},"personaId":"` + persona + `","ticket":{"provider":"codex","model":"fixture","sequence":8,"generation":2,"forceStart":true,"humanInteraction":true,"prompt":"original","pendingPrompts":["next"],"reservation":"` + prior + `"},"assignment":{"outcomeId":"` + outcome + `"}}],
 "waves":[{"id":"wave","resolvedAt":4,"members":[{"sessionId":"` + id + `","outcome":"done"}]}],
 "outcomes":[{"id":"` + outcome + `","assignments":[{"session":"` + id + `","generation":2}]}]}`)
	retryPlan := mode == "retryPlanReview"
	if retryPlan {
		state = json.RawMessage(strings.Replace(string(state), `"expired":true`, `"expired":true,"planReadiness":{"phase":"blocked","attempt":"`+submission+`"}`, 1))
	}
	if _, err = SaveSnapshot(ctx, db, nil, state); err != nil {
		t.Fatal(err)
	}
	gate, err := NewPromptAuthorityGate(owner)
	if err != nil {
		t.Fatal(err)
	}
	lease, err := gate.TryObserve()
	if err != nil {
		t.Fatal(err)
	}
	defer lease.Close()
	send := func(want bool) {
		added, stale, err := lease.QueueComposerPrompt(ctx, conn, id, submission, "follow up", "queue")
		if err != nil || added != want || want && (len(stale) != 1 || stale[0] != prior) {
			t.Fatalf("admission=%v stale=%v err=%v", added, stale, err)
		}
	}
	if _, err = conn.ExecContext(ctx, `UPDATE sessions SET workspace=? WHERE id=?`, `{"kind":"worktree","adoptedBy":"`+prior+`"}`, id); err != nil {
		t.Fatal(err)
	}
	if added, _, err := lease.QueueComposerPrompt(ctx, conn, id, submission, "follow up", "queue"); added || err == nil || !strings.Contains(err.Error(), "adopted") {
		t.Fatal("adopted worktree resumed", err)
	}
	if _, err = conn.ExecContext(ctx, `UPDATE sessions SET workspace=NULL WHERE id=?`, id); err != nil {
		t.Fatal(err)
	}
	if mode == "resume" || retryPlan {
		lease.Close()
		if _, err = gate.ResumeEmployee(ctx, db, id, id, retryPlan); err == nil {
			t.Fatal("inactive employee resumed itself")
		}
		stale, err := gate.ResumeEmployee(ctx, db, "", id, retryPlan)
		if err != nil || len(stale) != 1 || stale[0] != prior {
			t.Fatal("resume", err, stale)
		}
		if _, err = gate.ResumeEmployee(ctx, db, "", id, retryPlan); err == nil {
			t.Fatal("duplicated resume")
		}
	} else if control {
		title := "New role"
		input := ControlPrompt{Prompt: "follow up", Delivery: "steer", JobTitle: &title}
		if stale, err := lease.QueueControlPrompt(ctx, conn, id, input); err != nil || len(stale) != 1 || stale[0] != prior {
			t.Fatal("control revival", err)
		}
		for _, title := range []*string{&title, nil} {
			input.JobTitle = title
			if _, err := lease.QueueControlPrompt(ctx, conn, id, input); err == nil || err.Error() != "employee is queued, not running — steer needs a live turn" {
				t.Fatal("queued steer", err)
			}
		}
	} else {
		send(true)
		send(false)
	}
	raw, _, err := ReadSnapshot(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	var saved struct {
		Employees, RetiredEmployees []json.RawMessage
		Revision, NextSequence      int
	}
	if json.Unmarshal(raw, &saved) != nil || len(saved.RetiredEmployees) != 0 || len(saved.Employees) != 1 || saved.Revision != 4 || saved.NextSequence != 9 {
		t.Fatalf("invalid roster: %s", raw)
	}
	employee := saved.Employees[0]
	if control {
		if !strings.Contains(string(employee), `"jobTitle":"New role"`) || !strings.Contains(string(employee), `"humanInteraction":false`) {
			t.Fatal("retitle or capacity policy")
		}
		if _, err = lease.QueueControlPrompt(ctx, conn, id, ControlPrompt{Prompt: "additional", Delivery: "queue"}); err != nil {
			t.Fatal(err)
		}
		after, _, err := ReadSnapshot(ctx, db)
		if err != nil || !strings.Contains(string(after), `"follow up","additional"`) || strings.Contains(string(after), `"humanInteraction":true`) {
			t.Fatal("queued prompt changed capacity or lost ordering", err)
		}
	}
	prompt, _, err := BuildQueuedLaunchPrompt(employee, true, nil)
	if mode == "resume" || retryPlan {
		if err != nil || prompt != "You were interrupted — a question went unanswered. Verify the state of your partial work before continuing where it left off. Your unanswered question was: \"Use which branch?\"\n\nparked\n\nnext" || !strings.Contains(string(employee), `"resumeCount":1`) || !strings.Contains(string(employee), `"lastResumedCause":"unansweredAsk"`) {
			t.Fatal(prompt, err, string(employee))
		}
	} else if err != nil || !strings.Contains(prompt, "parked") || strings.Index(prompt, "next") < strings.Index(prompt, "parked") || strings.Index(prompt, "follow up") < strings.Index(prompt, "next") || strings.Contains(prompt, "original") {
		t.Fatal("invalid resumed prompt", prompt, err)
	}
	for _, key := range []string{`"generation":3`, `"forceStart":false`, `"bossAuthority":false`, `"state":"queued"`, `"transferredPromptIds":["` + parked + `"]`, `"verdict":"superseded"`} {
		if !strings.Contains(string(raw), key) {
			t.Fatalf("missing %s: %s", key, raw)
		}
	}
	if strings.Contains(string(raw), "resolvedAt") {
		t.Fatal("wave stayed resolved")
	}
}

func TestResumeChainFencesPendingAttempts(t *testing.T) {
	const id = "20000000-0000-4000-8000-000000000001"
	for _, later := range []string{`null`, `"20000000-0000-4000-8000-000000000002"`} {
		chain, err := continuityObject(json.RawMessage(`{"definitionVersion":4,"revision":9,"steps":[{"attempts":[{"employeeId":"` + id + `","executionReleased":true,"workspaceReleased":true,"sealed":{"evidence":"keep"}}]},{"attempts":[{"employeeId":` + later + `,"status":"waiting"}]}]}`))
		if err != nil {
			t.Fatal(err)
		}
		changed, err := resumeChain(chain, id, 100)
		if later != "null" {
			if changed || err == nil {
				t.Fatal("superseded attempt resumed")
			}
			continue
		}
		if err != nil || !changed {
			t.Fatal(err)
		}
		raw, _ := json.Marshal(chain)
		for _, key := range []string{`"status":"cancelled"`, `"status":"notStarted"`, `"revision":10`, `"type":"human"`, `"evidence":"keep"`, `"status":"queued"`} {
			if !strings.Contains(string(raw), key) {
				t.Fatalf("missing %s", key)
			}
		}
	}
}
