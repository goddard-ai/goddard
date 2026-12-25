//go:build darwin || linux

package boss

import (
	"encoding/json"
	"testing"
)

func TestStopSettlesLegacyAssignment(t *testing.T) {
	const session = "63a742e0-1642-42f0-b69d-9e8cee938d36"
	const outcome = "c6c65a82-3897-4abe-bfa6-21aa7e9159a3"
	state, err := continuityObject(json.RawMessage(`{"outcomes":[{"id":"` + outcome + `","finishingAssignment":"` + session + `"}]}`))
	if err != nil {
		t.Fatal(err)
	}
	employee, err := continuityObject(json.RawMessage(`{"createdAt":1,"queuedAt":2,"jobTitle":"Engineer","assignment":{"outcomeId":"` + outcome + `","finishesOutcome":true}}`))
	if err != nil {
		t.Fatal(err)
	}
	for _, now := range []uint64{3, 4} {
		if err := settleStoppedAssignment(state, employee, session, 2, now); err != nil {
			t.Fatal(err)
		}
	}
	var outcomes []struct {
		FinishingAssignment *string
		Assignments         []struct {
			Session         string
			Generation      uint64
			AssignedAt      uint64
			FinishesOutcome bool
			Settled         struct {
				Verdict string
				Cause   string
			}
		}
	}
	if err := json.Unmarshal(state["outcomes"], &outcomes); err != nil {
		t.Fatal(err)
	}
	if len(outcomes) != 1 || outcomes[0].FinishingAssignment != nil || len(outcomes[0].Assignments) != 1 {
		t.Fatalf("unexpected outcomes: %+v", outcomes)
	}
	row := outcomes[0].Assignments[0]
	if row.Session != session || row.Generation != 2 || row.AssignedAt != 2 || !row.FinishesOutcome || row.Settled.Verdict != "cancelled" || row.Settled.Cause != "stopped" {
		t.Fatalf("unexpected settled assignment: %+v", row)
	}
}

func TestPrepareActiveEmployeeStopKeepsReservation(t *testing.T) {
	for _, phase := range []string{"working", "dispatching"} {
		t.Run(phase, func(t *testing.T) {
			employee, err := continuityObject(json.RawMessage(`{"state":"` + phase + `","workspaceTransition":true,"ticket":{"generation":2,"reservation":"active-claim"}}`))
			if err != nil {
				t.Fatal(err)
			}
			ticket := string(employee["ticket"])
			changed, err := prepareActiveEmployeeStop(employee)
			if err != nil || !changed || string(employee["state"]) != `"finishing"` ||
				string(employee["cancelled"]) != "true" || string(employee["ticket"]) != ticket ||
				string(employee["workspaceTransition"]) != "false" {
				t.Fatalf("unexpected stop transition: %+v, changed=%v, err=%v", employee, changed, err)
			}
			if changed, err = prepareActiveEmployeeStop(employee); err != nil || changed {
				t.Fatalf("unexpected retry result: changed=%v, err=%v", changed, err)
			}
			state := make(map[string]json.RawMessage)
			changed, err = completeActiveEmployeeStop(state, employee, "employee", 10)
			if err != nil || !changed || string(employee["state"]) != `"expired"` || string(employee["expiredAt"]) != "10" {
				t.Fatalf("unexpected settlement: %+v, changed=%v, err=%v", employee, changed, err)
			}
			settledTicket, err := continuityObject(employee["ticket"])
			if err != nil || continuityPresent(settledTicket["reservation"]) || string(settledTicket["generation"]) != "2" {
				t.Fatalf("unexpected settled ticket: %+v, err=%v", settledTicket, err)
			}
			if changed, err = completeActiveEmployeeStop(state, employee, "employee", 11); err != nil || changed {
				t.Fatalf("unexpected settlement retry: changed=%v, err=%v", changed, err)
			}
		})
	}
}
