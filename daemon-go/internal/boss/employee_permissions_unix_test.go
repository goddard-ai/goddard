//go:build darwin || linux

package boss

import (
	"database/sql"
	"encoding/json"
	"errors"
	"testing"
)

func TestPermissionRetirementSurvivesFailedStop(t *testing.T) {
	gate, db, owner, task, _ := reportRoster(t)
	ctx := t.Context()
	var blockers PlanBlockers
	edit := func(caller, raw string) error {
		return gate.SetEmployeePermissions(ctx, db, caller, task, json.RawMessage(raw), &blockers)
	}
	if err := edit(task, `{"computerUse":true}`); err == nil {
		t.Fatal("worker granted itself computer use")
	}
	if err := edit(owner, `{"summonEmployees":true}`); err != nil {
		t.Fatal(err)
	}
	stops := 0
	failure := errors.New("provider busy")
	finish := func(stopErr error) error {
		return gate.FinishPermissionChange(ctx, db, task, func() error { stops++; return stopErr }, func(string) error { t.Fatal("idle reservation released"); return nil })
	}
	if err := finish(failure); err != nil || stops != 0 {
		t.Fatal("delegation edit retired runtime", err)
	}
	if err := edit(owner, `{"computerUse":true,"integrationIds":["fixture"]}`); err != nil {
		t.Fatal(err)
	}
	if err := finish(failure); !errors.Is(err, failure) {
		t.Fatal(err)
	}
	raw, _, err := ReadSnapshot(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	if grant, err := readComputerGrant(raw, task); err != nil || grant != nil {
		t.Fatal("old provider gained computer use", err)
	}
	if _, ids, err := integrationAssignment(raw, task); err != nil || len(ids) != 0 {
		t.Fatal("old provider gained integration", err)
	}
	if err = edit(owner, `{"computerUse":false}`); err == nil {
		t.Fatal("pending transition overwritten")
	}
	gate, err = NewPromptAuthorityGate(gate.owner)
	if err != nil {
		t.Fatal(err)
	}
	for range 2 {
		if err = finish(nil); err != nil {
			t.Fatal(err)
		}
	}
	if stops != 2 {
		t.Fatal("stale recovery stopped a successor")
	}
	raw, _, err = ReadSnapshot(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	check, err := EmployeeComputerAuthority(db, raw, task)
	if err != nil || check == nil || check(ctx) != nil {
		t.Fatal("new grant missing", err)
	}
	_, _, allowed, err := EmployeeIntegrations(ctx, db, task)
	if err != nil || allowed == nil || !allowed(ctx, "fixture") {
		t.Fatal("new integration missing", err)
	}
	if err = edit("", `{"computerUse":false,"integrationIds":[]}`); err != nil {
		t.Fatal(err)
	}
	if check(ctx) == nil || allowed(ctx, "fixture") {
		t.Fatal("old runtime retained revoked access")
	}
}

func TestSupervisorPermissionCeiling(t *testing.T) {
	const caller = "10000000-0000-4000-8000-000000000007"
	state := planFields{"employees": json.RawMessage(`[{"sessionId":"` + caller + `","permissions":{"integrationIds":["shared"],"summonEmployees":true}}]`)}
	employee := planFields{"permissions": json.RawMessage(`{"computerUse":true,"bucketIds":["old"],"integrationIds":["old"]}`)}
	changed, retire, err := permissionEdit(t.TempDir(), state, employee, caller, json.RawMessage(`{"summonEmployees":true,"integrationIds":["other","shared"]}`))
	if err != nil || !changed || !retire {
		t.Fatal(err)
	}
	var grants employeeGrants
	if json.Unmarshal(employee["permissions"], &grants) != nil || grants.Computer || !grants.Summon || len(grants.Buckets) != 0 || len(grants.Integrations) != 1 || grants.Integrations[0] != "shared" {
		t.Fatal("employee grants exceeded supervisor")
	}
}

func TestPlanRetryRetirementFencesAttempt(t *testing.T) {
	gate, db, _, task, _ := reportRoster(t)
	ctx := t.Context()
	const attempt = "10000000-0000-4000-8000-000000000008"
	const other = "10000000-0000-4000-8000-000000000009"
	retry := permissionTransition{Generation: 1, Resume: true, PlanRetryAttempt: attempt}
	setAttempt := func(id string) {
		t.Helper()
		err := gate.editEmployee(ctx, db, "", task, func(_ *sql.Conn, _, employee planFields) error {
			employee["planReadiness"], _ = json.Marshal(deliveryReadiness{Attempt: id, Phase: "blocked"})
			employee["permissionTransition"], _ = json.Marshal(retry)
			return nil
		})
		if err != nil {
			t.Fatal(err)
		}
	}
	setAttempt(attempt)
	stopErr := errors.New("stop failed")
	stops, cancels := 0, 0
	finish := func() error {
		return gate.FinishPermissionChange(ctx, db, task, func() error { stops++; return stopErr }, func(string) error { cancels++; return nil })
	}
	if err := finish(); !errors.Is(err, stopErr) || stops != 1 || cancels != 0 {
		t.Fatal(err, stops, cancels)
	}
	setAttempt(other)
	stopErr = nil
	if err := finish(); err == nil || stops != 1 || cancels != 0 {
		t.Fatal("retired replacement attempt", err, stops, cancels)
	}
}
