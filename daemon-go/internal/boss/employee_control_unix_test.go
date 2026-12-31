//go:build darwin || linux

package boss

import (
	"encoding/json"
	"os"
	"strings"
	"testing"
)

func TestEmployeePurposeAuthority(t *testing.T) {
	gate, db, coordinator, employee, other := reportRoster(t)
	ctx := t.Context()
	for _, caller := range []string{employee, other} {
		if err := gate.SetEmployeePurpose(ctx, db, caller, employee, "building"); err == nil {
			t.Fatal("unauthorized purpose edit")
		}
	}
	if err := gate.SetEmployeePurpose(ctx, db, coordinator, employee, "unknown"); err == nil {
		t.Fatal("invalid purpose")
	}
	if err := gate.SetEmployeePurpose(ctx, db, coordinator, employee, "building"); err != nil {
		t.Fatal(err)
	}
	raw, revision, err := ReadSnapshot(ctx, db)
	if err != nil || !strings.Contains(string(raw), `"purpose":"building"`) {
		t.Fatal("missing purpose", err)
	}
	retired := strings.Replace(string(raw), `"employees":`, `"retiredEmployees":`, 1)
	if _, err = SaveSnapshot(ctx, db, &revision, json.RawMessage(retired)); err != nil {
		t.Fatal(err)
	}
	if err = gate.SetEmployeePurpose(ctx, db, "", employee, "helping"); err != nil {
		t.Fatal(err)
	}
	raw, _, err = ReadSnapshot(ctx, db)
	var state struct {
		RetiredEmployees []struct {
			Purpose string
			Ticket  struct{ Generation int }
		}
	}
	if err != nil || json.Unmarshal(raw, &state) != nil || len(state.RetiredEmployees) != 1 || state.RetiredEmployees[0].Purpose != "helping" || state.RetiredEmployees[0].Ticket.Generation != 1 {
		t.Fatal("retired employee edit changed assignment", err)
	}
}

func TestRetagEmployeePlanPreservesAcceptedRevision(t *testing.T) {
	data, err := os.ReadFile("../../testdata/boss_plan_binding.json")
	if err != nil {
		t.Fatal(err)
	}
	var fixtures []struct{ State, Employee planFields }
	if err = json.Unmarshal(data, &fixtures); err != nil {
		t.Fatal(err)
	}
	state, employee := fixtures[0].State, fixtures[0].Employee
	original, item := string(employee["planBinding"]), employee["itemId"]
	var plans []struct{ ApprovedRevisions []planFields }
	if err = json.Unmarshal(state["planning"], &plans); err != nil {
		t.Fatal(err)
	}
	newer := plans[0].ApprovedRevisions[0]
	newer["id"] = json.RawMessage(`"30000000-0000-4000-8000-000000000099"`)
	var records []planFields
	if err = json.Unmarshal(state["planning"], &records); err != nil {
		t.Fatal(err)
	}
	var history []planFields
	if err = json.Unmarshal(records[0]["approvedRevisions"], &history); err != nil {
		t.Fatal(err)
	}
	records[0]["approvedRevisions"], _ = json.Marshal(append(history, newer))
	state["planning"], _ = json.Marshal(records)
	reselect := planFields{"plan": json.RawMessage(`"a.md"`)}
	if retire, err := retagEmployeePlan(state, employee, nil); err != nil || retire || string(employee["itemId"]) != string(item) {
		t.Fatal("omission cleared item", err)
	}
	if retire, err := retagEmployeePlan(state, employee, reselect); err != nil || !retire || continuityPresent(employee["itemId"]) || string(employee["planBinding"]) != original {
		t.Fatal("changed accepted revision", err)
	}
	if retire, err := retagEmployeePlan(state, employee, planFields{"item": item}); err != nil || !retire || string(employee["itemId"]) != string(item) {
		t.Fatal("failed to restore item", err)
	}
	if _, err = retagEmployeePlan(state, employee, planFields{"plan": json.RawMessage("null")}); err != nil || !continuityPresent(employee["planId"]) {
		t.Fatal("lost outcome plan", err)
	}
	delete(employee, "assignment")
	if _, err = retagEmployeePlan(state, employee, planFields{"plan": json.RawMessage("null")}); err == nil {
		t.Fatal("cleared a live binding")
	}
	employee["expired"] = json.RawMessage("true")
	employee["state"] = json.RawMessage(`"expired"`)
	if _, err = retagEmployeePlan(state, employee, reselect); err != nil || !strings.Contains(string(employee["planBinding"]), "30000000-") {
		t.Fatal("failed to select newer revision", err)
	}
	if _, err = retagEmployeePlan(state, employee, planFields{"plan": json.RawMessage("null")}); err != nil || continuityPresent(employee["planBinding"]) {
		t.Fatal("failed to clear expired binding", err)
	}
	employee["workGoal"] = json.RawMessage(`"assistant"`)
	if _, err = retagEmployeePlan(state, employee, reselect); err == nil {
		t.Fatal("assistant was retagged")
	}
}

func TestEmployeePlanRetirementFencesPreviousAttempt(t *testing.T) {
	gate, db, _, _, _ := reportRoster(t)
	ctx := t.Context()
	data, err := os.ReadFile("../../testdata/boss_plan_binding.json")
	if err != nil {
		t.Fatal(err)
	}
	var fixtures []struct{ State, Employee planFields }
	if err = json.Unmarshal(data, &fixtures); err != nil {
		t.Fatal(err)
	}
	state, employee := fixtures[0].State, fixtures[0].Employee
	id, err := continuityUUID(employee, "sessionId")
	if err != nil {
		t.Fatal(err)
	}
	var binding PlanBinding
	if err = json.Unmarshal(employee["planBinding"], &binding); err != nil {
		t.Fatal(err)
	}
	const attempt = "30000000-0000-4000-8000-000000000011"
	employee["state"] = json.RawMessage(`"working"`)
	employee["planReadiness"], _ = json.Marshal(deliveryReadiness{Binding: binding, Attempt: attempt, Runtime: "30000000-0000-4000-8000-000000000012", Delivered: true, Phase: "delivered"})
	state["employees"], _ = json.Marshal([]planFields{employee})
	state["revision"] = json.RawMessage("2")
	raw, _ := json.Marshal(state)
	_, revision, err := ReadSnapshot(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = SaveSnapshot(ctx, db, &revision, raw); err != nil {
		t.Fatal(err)
	}
	var blockers PlanBlockers
	edit := planFields{"item": json.RawMessage("null")}
	for _, want := range []bool{true, false} {
		retire, err := gate.SetEmployeePlan(ctx, db, "", id, edit, &blockers)
		if err != nil || retire != want {
			t.Fatal("retirement", retire, err)
		}
	}
	raw, _, err = ReadSnapshot(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	var roster struct {
		Employees []struct {
			ItemID        *string
			PlanReadiness deliveryReadiness
			PlanBlockers  []planNotice
		}
	}
	if err = json.Unmarshal(raw, &roster); err != nil {
		t.Fatal(err)
	}
	e := roster.Employees[0]
	if e.ItemID != nil || e.PlanReadiness.Phase != "blocked" || len(e.PlanBlockers) != 1 || e.PlanBlockers[0].ID != attempt || e.PlanBlockers[0].Error.Kind != "bindingChanged" {
		t.Fatal("old delivery survived retag")
	}
	if _, ok := blockers.pending.Load(attempt); !ok {
		t.Fatal("missing controller receipt update")
	}
}
