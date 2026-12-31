//go:build darwin || linux

package boss

import (
	"encoding/json"
	"slices"
	"testing"
)

func TestDelegationRechecksPersonaPinsAndGeneration(t *testing.T) {
	_, db, _, worker, persona := reportRoster(t)
	ctx := t.Context()
	grant, err := EmployeeAgentAuthority(ctx, db, worker)
	if err != nil || grant == nil {
		t.Fatal(err)
	}
	ctx = grant(ctx)
	raw, _, err := ReadSnapshot(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	state, err := continuityObject(raw)
	if err != nil {
		t.Fatal(err)
	}
	parent, err := lookupAssignmentEmployee(state, worker, false)
	if err != nil {
		t.Fatal(err)
	}
	parent["personaId"], _ = json.Marshal(persona)
	parent["permissions"] = json.RawMessage(`{"summonEmployees":true,"bucketIds":["shared"]}`)
	parent["pinnedFiles"] = json.RawMessage(`["docs","memory/private"]`)
	state["personas"], _ = json.Marshal([]map[string]string{{"id": persona}})
	snapshot := func() json.RawMessage {
		state["employees"], _ = json.Marshal([]planFields{parent})
		raw, _ := json.Marshal(state)
		return raw
	}
	if _, err = EmployeeDelegation(ctx, snapshot(), worker, worker, false); err == nil {
		t.Fatal("role switch allowed")
	}
	d, err := EmployeeDelegation(ctx, snapshot(), worker, persona, false)
	if err != nil {
		t.Fatal(err)
	}
	permissions, pins, err := d.Restrict(json.RawMessage(`{"bucketIds":["shared","extra"]}`), []string{"docs/a", "private", "plans/p.md", "memory/private", "docs/../secret"})
	if err != nil || !slices.Equal(pins, []string{"docs/a", "plans/p.md"}) {
		t.Fatal(pins, err)
	}
	var allowed employeeGrants
	if json.Unmarshal(permissions, &allowed) != nil || !slices.Equal(allowed.Buckets, []string{"shared"}) {
		t.Fatal("bucket grants exceeded parent")
	}
	parent["bossAuthority"] = json.RawMessage("true")
	if _, err = EmployeeDelegation(ctx, snapshot(), worker, persona, true); err == nil {
		t.Fatal("delegated Boss authority forwarded")
	}
	ticket, err := continuityObject(parent["ticket"])
	if err != nil {
		t.Fatal(err)
	}
	ticket["generation"] = json.RawMessage("2")
	parent["ticket"], _ = json.Marshal(ticket)
	if _, err = EmployeeDelegation(ctx, snapshot(), worker, persona, false); err == nil {
		t.Fatal("stale supervisor admitted child")
	}
}
