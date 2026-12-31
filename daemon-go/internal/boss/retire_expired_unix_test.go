//go:build darwin || linux

package boss

import (
	"database/sql"
	"encoding/json"
	"testing"
)

func TestRetirementBoundaries(t *testing.T) {
	at := uint64(20)
	for _, goal := range []string{"errand", "actor", "assistant", "goal"} {
		row := retirementRecord{State: "expired", ExpiredAt: &at, WorkGoal: goal}
		age := uint64(3600)
		if goal == "goal" {
			age = 86401
		}
		if row.due(at-1) || row.due(at+age-1) || !row.due(at+age) {
			t.Fatal(goal)
		}
		row.NeedsAttention = true
		if row.due(at + age) {
			t.Fatal("flagged", goal)
		}
		row.NeedsAttention = false
		row.ResourceRelease = "pending"
		if row.due(at + age) {
			t.Fatal("unreleased", goal)
		}
	}
}

func TestRetireExpiredRechecksAttention(t *testing.T) {
	gate, db, _, task, _ := reportRoster(t)
	ctx := t.Context()
	if err := gate.editEmployee(ctx, db, "", task, func(_ *sql.Conn, _, row planFields) error {
		row["state"] = json.RawMessage(`"expired"`)
		row["expiredAt"] = json.RawMessage("100")
		row["workGoal"] = json.RawMessage(`"actor"`)
		return nil
	}); err != nil {
		t.Fatal(err)
	}
	read := func() (json.RawMessage, int64) {
		t.Helper()
		raw, rev, err := ReadSnapshot(ctx, db)
		if err != nil {
			t.Fatal(err)
		}
		return raw, rev
	}
	observed, _ := read()
	flag := func(value bool) {
		t.Helper()
		op := planFields{"type": json.RawMessage(`"setEmployeeAttention"`)}
		op["sessionId"], _ = json.Marshal(task)
		op["needsAttention"], _ = json.Marshal(value)
		if _, err := gate.EditRoster(ctx, db, "", op, nil); err != nil {
			t.Fatal(err)
		}
	}
	flag(true)
	flagged, rev := read()
	if err := gate.RetireExpired(ctx, db, observed, 3700); err != nil {
		t.Fatal(err)
	}
	if current, next := read(); next != rev || string(current) != string(flagged) {
		t.Fatal("retired newly flagged employee")
	}
	flag(false)
	before, rev := read()
	for range 2 {
		if err := gate.RetireExpired(ctx, db, before, 3700); err != nil {
			t.Fatal(err)
		}
	}
	after, next := read()
	var previous, current struct{ Employees, RetiredEmployees []json.RawMessage }
	if json.Unmarshal(before, &previous) != nil || json.Unmarshal(after, &current) != nil || next != rev+1 || len(current.Employees) != 0 || len(current.RetiredEmployees) != 1 || string(previous.Employees[0]) != string(current.RetiredEmployees[0]) {
		t.Fatal("retirement lost or duplicated data", string(after))
	}
	var sessions int
	if err := db.QueryRowContext(ctx, "SELECT count(*) FROM sessions WHERE id=? AND archived_at IS NULL", task).Scan(&sessions); err != nil || sessions != 1 {
		t.Fatal("retired session lost", err)
	}
}
