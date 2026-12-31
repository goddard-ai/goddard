package boss

import (
	"encoding/json"
	"strconv"
	"strings"
	"testing"
)

func TestEmployeeComputerAuthority(t *testing.T) {
	const task = "10000000-0000-4000-8000-000000000001"
	const supervisor = "10000000-0000-4000-8000-000000000002"
	const employee = `{"sessionId":"` + task + `","supervisorId":"` + supervisor + `","permissions":{"computerUse":true},"state":"dispatching","ticket":{"generation":1,"reservation":"10000000-0000-4000-8000-000000000003"}}`
	const raw = `{"revision":1,"identity":{"id":"` + supervisor + `"},"employees":[` + employee + `]}`
	db := testDB(t)
	ctx := t.Context()
	rev, err := SaveSnapshot(ctx, db, nil, json.RawMessage(raw))
	if err != nil {
		t.Fatal(err)
	}
	check, err := EmployeeComputerAuthority(db, json.RawMessage(raw), task)
	if err != nil || check == nil {
		t.Fatal(err)
	}
	if err = check(ctx); err != nil {
		t.Fatal(err)
	}
	for _, change := range []string{
		strings.Replace(raw, "dispatching", "queued", 1),
		strings.Replace(raw, "dispatching", "expired", 1),
		strings.Replace(raw, "true", "false", 1),
		strings.Replace(raw, "true", "null", 1),
		strings.Replace(raw, "true", `true,"computerUse":false`, 1),
		strings.Replace(raw, `"state":`, `"cancelled":true,"state":`, 1),
		strings.Replace(raw, `"state":`, `"workGoal":"assistant","state":`, 1),
		strings.Replace(raw, `"employees":`, `"sessionId":"`+task+`","employees":`, 1),
		strings.Replace(raw, employee, employee+","+employee, 1),
	} {
		if grant, _ := readComputerGrant(json.RawMessage(change), task); grant != nil {
			t.Fatal("unauthorized employee grant")
		}
	}
	working := strings.Replace(strings.Replace(raw, "dispatching", "working", 1), `"revision":1`, `"revision":2`, 1)
	rev, err = SaveSnapshot(ctx, db, &rev, json.RawMessage(working))
	if err != nil {
		t.Fatal(err)
	}
	if err = check(ctx); err != nil {
		t.Fatal(err)
	}
	changed := strings.Replace(strings.Replace(working, `"revision":2`, `"revision":3`, 1), `"generation":1`, `"generation":2`, 1)
	if _, err = SaveSnapshot(ctx, db, &rev, json.RawMessage(changed)); err != nil {
		t.Fatal(err)
	}
	if err = check(ctx); err == nil {
		t.Fatal("reticketed employee retained old kernel")
	}
}

func TestEmployeeIntegrationsFollowActiveTicket(t *testing.T) {
	const task = "10000000-0000-4000-8000-000000000001"
	const supervisor = "10000000-0000-4000-8000-000000000002"
	const raw = `{"revision":1,"identity":{"id":"` + supervisor + `"},"employees":[{"sessionId":"` + task + `","supervisorId":"` + supervisor + `","permissions":{"integrationIds":["remote"]},"state":"dispatching","ticket":{"generation":1,"reservation":"10000000-0000-4000-8000-000000000003"}}]}`
	db, ctx := testDB(t), t.Context()
	rev, err := SaveSnapshot(ctx, db, nil, json.RawMessage(raw))
	if err != nil {
		t.Fatal(err)
	}
	_, ids, allowed, err := EmployeeIntegrations(ctx, db, task)
	if err != nil || len(ids) != 1 || !allowed(ctx, "remote") || allowed(ctx, "other") {
		t.Fatalf("initial permissions: %v", err)
	}
	_, ids, principal, err := EmployeeIntegrations(ctx, db, supervisor)
	if err != nil || len(ids) != 0 || principal(ctx, "remote") {
		t.Fatalf("principal permissions: %v", err)
	}
	for i, change := range []string{
		strings.Replace(raw, "dispatching", "working", 1),
		strings.Replace(raw, "remote", "other", 1),
		strings.Replace(raw, "dispatching", "expired", 1),
		strings.Replace(raw, `"generation":1`, `"generation":2`, 1),
	} {
		change = strings.Replace(change, `"revision":1`, `"revision":`+strconv.Itoa(i+2), 1)
		rev, err = SaveSnapshot(ctx, db, &rev, json.RawMessage(change))
		if err != nil {
			t.Fatal(err)
		}
		if allowed(ctx, "remote") != (i == 0) || allowed(ctx, "other") {
			t.Fatalf("incorrect grant after update %d", i)
		}
	}
}
