//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func TestPlanBlockerRuntimeReport(t *testing.T) {
	const task = "10000000-0000-4000-8000-000000000001"
	const attempt = "10000000-0000-4000-8000-000000000002"
	const runtime = "10000000-0000-4000-8000-000000000003"
	const line = "PLAN-BLOCKER " + attempt + " " + runtime + " integrity"
	d := PlanDelivery{binding: PlanBinding{OwnerID: task, PlanID: attempt}, record: planRecord{Receipt: planReceipt{Assignment: task, Attempt: attempt, Runtime: runtime}}}
	var blockers PlanBlockers
	observe := blockers.Observer(&d)
	text := func(delta string) bool { payload, _ := json.Marshal(delta); return observe("textDelta", payload) }
	for _, invalid := range []string{strings.Replace(line, attempt, task, 1), strings.Replace(line, runtime, task, 1), line + " secret", "example " + line, strings.Repeat("x", 65537) + line} {
		if text(invalid + "\n") {
			t.Fatal("unowned or malformed report accepted")
		}
	}
	if text(line[:10]) || observe("turnFinished", nil) || text(line[10:]+"\n") {
		t.Fatal("combined separate turns")
	}
	if text("private output\n"+line[:21]) || text(line[21:]) || !observe("turnFinished", nil) {
		t.Fatal("missed split end-of-turn report")
	}
	value, ok := blockers.pending.Load(attempt)
	if !ok {
		t.Fatal("missing pending blocker")
	}
	report := value.(planBlocker)
	employee := planFields{"state": json.RawMessage(`"working"`)}
	employee["sessionId"], _ = json.Marshal(task)
	employee["planBinding"], _ = json.Marshal(d.binding)
	ready := d.deliveredReadiness()
	ready.Attempt = task
	employee["planReadiness"], _ = json.Marshal(ready)
	if changed, err := report.apply(employee, 1); err != nil || changed {
		t.Fatal("changed a replacement attempt", err)
	}
	employee["planReadiness"], _ = json.Marshal(d.deliveredReadiness())
	ctx := context.Background()
	root := t.TempDir()
	owner, err := storage.OpenDataDirectoryOwner(root, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer owner.Close()
	gate, err := NewPromptAuthorityGate(owner)
	if err != nil {
		t.Fatal(err)
	}
	db, err := sql.Open("sqlite3", filepath.Join(root, "app.db")+"?_synchronous=FULL")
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
	state, _ := json.Marshal(map[string]any{"revision": 1, "employees": []planFields{employee}})
	if _, err = SaveSnapshot(ctx, db, nil, state); err != nil {
		t.Fatal(err)
	}
	d.root = root
	d.record.Withheld = []json.RawMessage{}
	d.record.Receipt.Delivered = true
	d.record.Receipt.Phase = "delivered"
	if err = d.save(true); err != nil {
		t.Fatal(err)
	}
	dir, err := bossDirectory(root, "plan-delivery/"+task, false)
	if err != nil {
		t.Fatal(err)
	}
	defer dir.Close()
	if err = publishBossFile(int(dir.Fd()), "current-attempt", attempt, false); err != nil {
		t.Fatal(err)
	}
	for range 2 {
		blockers.pending.Store(attempt, report)
		if err = blockers.Flush(ctx, db, gate); err != nil {
			t.Fatal(err)
		}
	}
	saved, err := loadPlanRecord(dir, root, task)
	if err != nil || !saved.Receipt.Delivered || saved.Receipt.Phase != "blocked" || saved.Receipt.Failure == nil || !strings.Contains(*saved.Receipt.Failure, "integrity") {
		t.Fatal("missing controller blocker receipt", err)
	}
	raw, _, err := ReadSnapshot(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	var roster struct {
		Revision  int
		Employees []struct {
			PlanReadiness deliveryReadiness
			PlanBlockers  []struct {
				ID                   string
				Error                PlanBindingError
				SupervisorNotifiedAt *int
			}
		}
	}
	if err = json.Unmarshal(raw, &roster); err != nil {
		t.Fatal(err)
	}
	e := roster.Employees[0]
	if roster.Revision != 2 || e.PlanReadiness.Phase != "blocked" || !e.PlanReadiness.Delivered || len(e.PlanBlockers) != 1 || e.PlanBlockers[0].ID != attempt || e.PlanBlockers[0].Error.Kind != "integrity" || e.PlanBlockers[0].SupervisorNotifiedAt != nil || strings.Contains(string(raw), "private output") {
		t.Fatal("incorrect persisted plan blocker")
	}
	observe = blockers.Observer(&d)
	if !text(line + "\r\nmore") {
		t.Fatal("missed complete line")
	}
	if !blockers.Observer(&d)("processExited", nil) {
		t.Fatal("missed runtime exit")
	}
}
