//go:build darwin || linux

package boss

import (
	"database/sql"
	"encoding/json"
	"errors"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
)

func TestEmployeeResources(t *testing.T) {
	gate, db, owner, task, _ := reportRoster(t)
	ctx := t.Context()
	broker, err := resourcebroker.New(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	ticket := func() planFields {
		t.Helper()
		raw, _, err := ReadSnapshot(ctx, db)
		if err != nil {
			t.Fatal(err)
		}
		state, err := continuityObject(raw)
		if err != nil {
			t.Fatal(err)
		}
		employee, err := lookupAssignmentEmployee(state, task, false)
		if err != nil {
			t.Fatal(err)
		}
		fields, err := continuityObject(employee["ticket"])
		if err != nil {
			t.Fatal(err)
		}
		return fields
	}
	edit := func(raw string) {
		t.Helper()
		if err := gate.SetEmployeeResources(ctx, db, owner, task, json.RawMessage(raw), broker); err != nil {
			t.Fatal(err)
		}
	}
	if err = gate.SetEmployeeResources(ctx, db, task, task, json.RawMessage("{}"), broker); err == nil {
		t.Fatal("employee changed its own ticket")
	}
	if err = gate.editEmployee(ctx, db, "", task, func(_ *sql.Conn, _, employee planFields) error {
		employee["state"] = json.RawMessage(`"queued"`)
		employee["ticket"] = json.RawMessage(`{"generation":2,"provider":"codex","model":"fixture"}`)
		return nil
	}); err != nil {
		t.Fatal(err)
	}
	edit(`{"native_builds":1}`)
	queued := ticket()
	if string(queued["generation"]) != "2" || continuityPresent(queued["pendingResources"]) || !continuityPresent(queued["resources"]) {
		t.Fatal("queued edit did not preserve generation")
	}
	if err = gate.editEmployee(ctx, db, "", task, func(_ *sql.Conn, _, employee planFields) error {
		employee["state"] = json.RawMessage(`"working"`)
		return nil
	}); err != nil {
		t.Fatal(err)
	}
	edit(`{"exclusive":["fixture"]}`)
	pending := ticket()
	if string(pending["resources"]) != string(queued["resources"]) || !continuityPresent(pending["pendingReservation"]) {
		t.Fatal("held set changed before grant")
	}
	failed := errors.New("no runtime")
	retry := func(anchorErr error) error {
		return gate.RetryEmployeeResources(ctx, db, task, broker, func(string) error { return anchorErr })
	}
	if err = retry(failed); !errors.Is(err, failed) {
		t.Fatal("expected host verification failure", err)
	}
	if string(ticket()["pendingReservation"]) != string(pending["pendingReservation"]) {
		t.Fatal("lost pending grant")
	}
	edit(`{"native_builds":1}`)
	if continuityPresent(ticket()["pendingReservation"]) {
		t.Fatal("held set did not withdraw change")
	}
	status, err := broker.Operate(task, "", resourcebroker.Operation{Action: "status"})
	if err != nil || len(status.Reservations) != 0 {
		t.Fatal("superseded grant leaked", err)
	}
	edit(`{"exclusive":["fixture"]}`)
	const other = "10000000-0000-4000-8000-000000000007"
	const claim = "10000000-0000-4000-8000-000000000008"
	_, err = broker.Operate(other, "", resourcebroker.Operation{Action: "admission", ID: claim, Purpose: "competing task", Resources: resourcebroker.ResourceSet{Exclusive: []string{"fixture"}}, Claim: resourcebroker.AdmissionClaim{Daemon: owner, Provider: "codex", Model: "fixture", LiveLimit: 2, HardCap: 2}})
	if err != nil {
		t.Fatal(err)
	}
	if err = retry(failed); err != nil {
		t.Fatal(err)
	}
	pending = ticket()
	if string(pending["blockedBy"]) == "[]" || !continuityPresent(pending["blockedBy"]) || string(pending["resources"]) != string(queued["resources"]) {
		t.Fatal("missing contention blocker or lost held resources")
	}
	if err = broker.CancelPrepared(other, claim); err != nil {
		t.Fatal(err)
	}
	if err = retry(nil); err != nil {
		t.Fatal(err)
	}
	settled := ticket()
	if string(settled["reservation"]) != string(pending["pendingReservation"]) || string(settled["resources"]) != string(pending["pendingResources"]) || continuityPresent(settled["pendingReservation"]) {
		t.Fatal("grant did not swap")
	}
	grant, err := EmployeeAgentAuthority(ctx, db, task)
	if err != nil || grant == nil {
		t.Fatal("missing assignment", err)
	}
	edit(`{"exclusive":["replacement"]}`)
	if err = retry(nil); err != nil {
		t.Fatal(err)
	}
	current, err := EmployeeReservation(grant(ctx), db, task, resourcebroker.Operation{Action: "acquire"})
	if err != nil || current == "" || string(ticket()["reservation"]) != `"`+current+`"` {
		t.Fatal("assignment lost its replacement grant", err)
	}
	if _, err = EmployeeReservation(grant(ctx), db, task, resourcebroker.Operation{Action: "cancel", ID: current}); err == nil {
		t.Fatal("employee could release its own admission")
	}
	if err = gate.editEmployee(ctx, db, "", task, func(_ *sql.Conn, _, employee planFields) error {
		employee["state"] = json.RawMessage(`"expired"`)
		return nil
	}); err != nil {
		t.Fatal(err)
	}
	if _, err = EmployeeReservation(grant(ctx), db, task, resourcebroker.Operation{Action: "acquire"}); err == nil {
		t.Fatal("stale employee borrowed admission")
	}
}
