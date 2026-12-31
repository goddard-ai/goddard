//go:build darwin || linux

package boss

import (
	"database/sql"
	"encoding/json"
	"errors"
	"math"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestQueuedComposerCommitAndRetry(t *testing.T) {
	ctx := t.Context()
	root := t.TempDir()
	owner, err := storage.OpenDataDirectoryOwner(root, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer owner.Close()
	db, err := sql.Open("sqlite3", filepath.Join(root, "app.db"))
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	schema, err := os.ReadFile("../../../db/migrations/0033_clever_nitro.sql")
	if err != nil {
		t.Fatal(err)
	}
	if _, err = db.Exec(string(schema)); err != nil {
		t.Fatal(err)
	}
	fixture, err := os.ReadFile("../../testdata/boss_queue_admission.json")
	if err != nil {
		t.Fatal(err)
	}
	var cases []struct {
		Identity string
		Employee json.RawMessage
	}
	if err = json.Unmarshal(fixture, &cases); err != nil {
		t.Fatal(err)
	}
	state, err := json.Marshal(map[string]any{"revision": 1, "identity": map[string]string{"id": cases[0].Identity}, "employees": []json.RawMessage{cases[0].Employee}, "resourcePolicy": map[string]any{"modelLimits": []any{map[string]any{"provider": "codex", "model": "fixture", "liveLimit": 0, "hardCap": 0}}}})
	if err != nil {
		t.Fatal(err)
	}
	if _, err = SaveSnapshot(ctx, db, nil, state); err != nil {
		t.Fatal(err)
	}
	gate, err := NewPromptAuthorityGate(owner)
	if err != nil {
		t.Fatal(err)
	}
	const id = "20000000-0000-4000-8000-000000000001"
	send := func(text string) (bool, error) {
		lease, err := gate.TryObserve()
		if err != nil {
			return false, err
		}
		defer lease.Close()
		conn, err := db.Conn(ctx)
		if err != nil {
			return false, err
		}
		defer conn.Close()
		if _, err = conn.ExecContext(ctx, "PRAGMA synchronous=FULL"); err != nil {
			return false, err
		}
		added, _, err := lease.QueueComposerPrompt(ctx, conn, id, "20000000-0000-4000-8000-000000000009", text, "interrupt")
		return added, err
	}
	if _, err = db.Exec(`CREATE TRIGGER reject_composer BEFORE UPDATE ON boss_coordinator BEGIN SELECT RAISE(ABORT,'rollback'); END`); err != nil {
		t.Fatal(err)
	}
	if added, err := send("again"); added || err == nil {
		t.Fatal("accepted failed commit")
	}
	if _, err = db.Exec("DROP TRIGGER reject_composer"); err != nil {
		t.Fatal(err)
	}
	if added, err := send("again"); !added || err != nil {
		t.Fatal("not accepted", err)
	}
	if added, err := send("again"); added || err != nil {
		t.Fatal("retry not idempotent", err)
	}
	if added, err := send("different"); added || err == nil {
		t.Fatal("mismatched retry accepted")
	}
	raw, revision, err := ReadSnapshot(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	var saved struct {
		Employees []json.RawMessage
		Revision  int
	}
	if json.Unmarshal(raw, &saved) != nil || saved.Revision != 2 || len(saved.Employees) != 1 {
		t.Fatal("invalid revision")
	}
	employee := saved.Employees[0]
	prompt, _, err := BuildQueuedLaunchPrompt(employee, false, nil)
	if err != nil || strings.Count(prompt, "again") != 1 {
		t.Fatal("wrong prompt", err)
	}
	request, err := BuildQueuedAdmission(raw, employee)
	if err != nil || request.Operation.Claim.HardCap != math.MaxUint32 || request.Operation.Claim.SkipWaitOrder {
		t.Fatal("incorrect human admission", err)
	}

	var working composerFields
	if err = json.Unmarshal(employee, &working); err != nil {
		t.Fatal(err)
	}
	working["state"] = json.RawMessage(`"working"`)
	ticket, err := continuityObject(working["ticket"])
	if err != nil {
		t.Fatal(err)
	}
	ticket["reservation"] = json.RawMessage(`"20000000-0000-4000-8000-000000000014"`)
	working["ticket"], _ = json.Marshal(ticket)
	updated, err := json.Marshal(map[string]any{"revision": 3, "employees": []composerFields{working}, "identity": map[string]string{"id": cases[0].Identity}})
	if err != nil {
		t.Fatal(err)
	}
	if _, err = SaveSnapshot(ctx, db, &revision, updated); err != nil {
		t.Fatal(err)
	}
	if added, err := send("again"); added || err != nil {
		t.Fatal("duplicate after launch", err)
	}
	lease, err := gate.TryObserve()
	if err != nil {
		t.Fatal(err)
	}
	defer lease.Close()
	conn, err := db.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	const steer = "20000000-0000-4000-8000-000000000015"
	input := ControlPrompt{ID: steer, Prompt: "redirect", Delivery: "steer"}
	if err := lease.RecordComposerSteer(ctx, conn, id, input, false, storage.EmployeeSteerDelivery{Turn: "turn"}); err != nil {
		t.Fatal(err)
	}
	if _, _, err := lease.QueueComposerPrompt(ctx, conn, id, steer, input.Prompt, input.Delivery); err == nil || !strings.Contains(err.Error(), "uncertain") {
		t.Fatal("lost steer intent", err)
	}
	changed := input
	changed.Prompt = "replacement"
	if err := lease.RecordComposerSteer(ctx, conn, id, changed, false, storage.EmployeeSteerDelivery{Turn: "turn", Accepted: true}); err == nil {
		t.Fatal("accepted changed steer")
	}
	if err := lease.RecordComposerSteer(ctx, conn, id, input, false, storage.EmployeeSteerDelivery{Turn: "turn", Accepted: true}); err != nil {
		t.Fatal(err)
	}
	if added, _, err := lease.QueueComposerPrompt(ctx, conn, id, steer, input.Prompt, input.Delivery); added || err != nil {
		t.Fatal("replayed accepted steer", err)
	}
	const next = "20000000-0000-4000-8000-000000000010"
	if _, _, err = lease.QueueComposerPrompt(ctx, conn, id, next, "live", "steer"); !errors.Is(err, ErrComposerLive) {
		t.Fatal("steer", err)
	}
	if _, _, err = lease.QueueComposerPrompt(ctx, conn, id, next, "live", "interrupt"); !errors.Is(err, ErrComposerLive) {
		t.Fatal("missing live route", err)
	}
	for _, end := range []string{"ROLLBACK", "COMMIT"} {
		if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
			t.Fatal(err)
		}
		if err = lease.AcceptLiveComposer(ctx, conn, id, next, "live", "interrupt"); err != nil {
			t.Fatal(err)
		}
		if _, err = conn.ExecContext(ctx, end); err != nil {
			t.Fatal(err)
		}
		if allowed, err := AuthorizeLiveComposer(ctx, conn, id, next, "live", nil); err != nil || allowed != (end == "COMMIT") {
			t.Fatal(end, allowed, err)
		}
	}
	other := "20000000-0000-4000-8000-000000000012"
	if allowed, err := AuthorizeLiveComposer(ctx, conn, id, next, "live", &other); err != nil || allowed {
		t.Fatal("used human receipt for supervisor", err)
	}
	if allowed, err := AuthorizeLiveComposer(ctx, conn, id, next, "changed", nil); allowed || err != nil {
		t.Fatal("accepted changed content", err)
	}
	if added, _, err := lease.QueueComposerPrompt(ctx, conn, id, next, "live", "interrupt"); added || err != nil {
		t.Fatal("retry", err)
	}
}
