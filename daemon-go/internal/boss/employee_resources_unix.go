//go:build darwin || linux

package boss

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"reflect"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
)

// The caller holds the task lifecycle lock through both the roster edit and
// cleanup. A running employee keeps its existing grant until the new one is
// anchored to its runtime. The pending ID makes an interrupted attempt retryable.
func (g *PromptAuthorityGate) SetEmployeeResources(ctx context.Context, db *sql.DB, caller, task string, raw json.RawMessage, broker *resourcebroker.Broker) error {
	set, err := resourcebroker.DecodeResourceSet(raw)
	if err != nil {
		return err
	}
	if err = broker.ValidateAdmission(set); err != nil {
		return err
	}
	encoded, err := json.Marshal(set)
	if err != nil {
		return err
	}
	var stale string
	err = g.editEmployee(ctx, db, caller, task, func(_ *sql.Conn, state, employee planFields) error {
		active, err := lookupAssignmentEmployee(state, task, false)
		if err != nil {
			return err
		}
		expired, err := bossEmployeeExpired(employee)
		if err != nil {
			return err
		}
		if active == nil || expired || continuityPresent(employee["resourceRelease"]) || continuityPresent(employee["permissionTransition"]) {
			return errors.New("employee is unavailable for resource changes")
		}
		ticket, err := continuityObject(employee["ticket"])
		if err != nil {
			return err
		}
		lifecycle, err := planStringDefault(employee, "state", "working")
		if err != nil {
			return err
		}
		switch lifecycle {
		case "queued":
			ticket["resources"] = encoded
		case "working":
			held := resourcebroker.ResourceSet{Exclusive: []string{}}
			if continuityPresent(ticket["resources"]) {
				held, err = resourcebroker.DecodeResourceSet(ticket["resources"])
				if err != nil {
					return err
				}
			}
			if continuityPresent(ticket["pendingReservation"]) {
				stale, err = continuityUUID(ticket, "pendingReservation")
				if err != nil {
					return err
				}
			}
			if reflect.DeepEqual(held, set) {
				delete(ticket, "pendingResources")
				delete(ticket, "pendingReservation")
				ticket["blockedBy"] = json.RawMessage("[]")
			} else {
				id, err := resourcebroker.NewReservationID()
				if err != nil {
					return err
				}
				ticket["pendingReservation"], _ = json.Marshal(id)
				ticket["pendingResources"] = encoded
			}
		default:
			return errors.New("employee is neither queued nor working")
		}
		if stale != "" {
			employee["resourceRelease"], _ = json.Marshal(stale)
		}
		employee["ticket"], err = json.Marshal(ticket)
		return err
	})
	if err != nil || stale == "" {
		return err
	}
	return g.FinishResourceRelease(ctx, db, task, stale, broker)
}

var errUnchangedResources = errors.New("unchanged resource blockers")

// RetryEmployeeResources runs under the lifecycle lock. No database transaction
// spans a broker operation or a runtime host verification.
func (g *PromptAuthorityGate) RetryEmployeeResources(ctx context.Context, db *sql.DB, task string, broker *resourcebroker.Broker, anchor func(string) error) error {
	raw, _, err := ReadSnapshot(ctx, db)
	if err != nil {
		return err
	}
	state, err := continuityObject(raw)
	if err != nil {
		return err
	}
	employee, err := lookupAssignmentEmployee(state, task, false)
	if err != nil || employee == nil || continuityPresent(employee["permissionTransition"]) || continuityPresent(employee["resourceRelease"]) {
		return err
	}
	ticket, err := continuityObject(employee["ticket"])
	if err != nil || !continuityPresent(ticket["pendingResources"]) {
		return err
	}
	id, err := continuityUUID(ticket, "pendingReservation")
	if err != nil {
		return err
	}
	requestFor := func(state, employee planFields) (QueuedAdmission, error) {
		ticket, err := continuityObject(employee["ticket"])
		if err != nil {
			return QueuedAdmission{}, err
		}
		current, err := continuityUUID(ticket, "pendingReservation")
		expired, expiryErr := bossEmployeeExpired(employee)
		lifecycle, stateErr := planStringDefault(employee, "state", "working")
		if err != nil || current != id || expiryErr != nil || expired || stateErr != nil || lifecycle != "working" || continuityPresent(employee["permissionTransition"]) {
			return QueuedAdmission{}, errors.New("pending resource update changed")
		}
		snapshot, err := json.Marshal(state)
		if err != nil {
			return QueuedAdmission{}, err
		}
		record, err := json.Marshal(employee)
		if err != nil {
			return QueuedAdmission{}, err
		}
		request, err := BuildQueuedAdmission(snapshot, record)
		if err != nil {
			return request, err
		}
		request.Reservation, request.Operation.ID = id, id
		request.Operation.Resources, err = resourcebroker.DecodeResourceSet(ticket["pendingResources"])
		return request, err
	}
	request, err := requestFor(state, employee)
	if err != nil {
		return err
	}
	granted, status, err := TryQueuedAdmission(broker, request)
	if err != nil {
		return err
	}
	if granted {
		if err = anchor(id); err != nil {
			return err
		}
	}
	var stale string
	err = g.editEmployee(ctx, db, "", task, func(_ *sql.Conn, state, employee planFields) error {
		active, err := lookupAssignmentEmployee(state, task, false)
		if err != nil || active == nil {
			return errors.New("employee left active roster")
		}
		current, err := requestFor(state, employee)
		if err != nil {
			return err
		}
		if !reflect.DeepEqual(current, request) {
			return errors.New("resource claim changed during admission")
		}
		ticket, err := continuityObject(employee["ticket"])
		if err != nil {
			return err
		}
		if !granted {
			blockers, err := json.Marshal(status.AdmissionBlockers)
			if err != nil {
				return err
			}
			if bytes.Equal(ticket["blockedBy"], blockers) {
				return errUnchangedResources
			}
			ticket["blockedBy"] = blockers
		} else {
			if continuityPresent(ticket["reservation"]) {
				stale, err = continuityUUID(ticket, "reservation")
				if err != nil {
					return err
				}
			}
			if stale != "" && !continuityPresent(ticket["assignmentReservation"]) {
				ticket["assignmentReservation"] = ticket["reservation"]
			}
			ticket["resources"] = ticket["pendingResources"]
			ticket["reservation"] = ticket["pendingReservation"]
			delete(ticket, "pendingResources")
			delete(ticket, "pendingReservation")
			ticket["blockedBy"] = json.RawMessage("[]")
		}
		if stale != "" {
			employee["resourceRelease"], _ = json.Marshal(stale)
		}
		employee["ticket"], err = json.Marshal(ticket)
		return err
	})
	if errors.Is(err, errUnchangedResources) {
		return nil
	}
	if err != nil || stale == "" {
		return err
	}
	return g.FinishResourceRelease(ctx, db, task, stale, broker)
}

// EmployeeReservation resolves the current grant for a scoped helper. A
// long-lived provider's environment cannot follow in-place reservation swaps.
// The broker verifies ownership and subset membership when borrowing.
func EmployeeReservation(ctx context.Context, db *sql.DB, task string, op resourcebroker.Operation) (string, error) {
	_, scoped := ctx.Value(employeeAssignmentKey{}).(employeeAssignment)
	if !scoped {
		return "", nil
	}
	var data []byte
	err := db.QueryRowContext(ctx, `SELECT data FROM boss_records
 WHERE collection='employees' AND json_extract(data,'$.sessionId')=?`, task).Scan(&data)
	if err != nil {
		return "", err
	}
	employee, err := continuityObject(data)
	if err != nil {
		return "", err
	}
	if err = verifyEmployeeGrant(ctx, employee); err != nil {
		return "", err
	}
	ticket, err := continuityObject(employee["ticket"])
	if err != nil {
		return "", err
	}
	held, err := continuityUUID(ticket, "reservation")
	if err != nil {
		return "", err
	}
	if op.ID != "" && op.Action != "status" && op.Action != "lease_status" {
		pending, err := optionalPlanUUID(ticket, "pendingReservation")
		if err != nil {
			return "", err
		}
		if held == op.ID || pending == op.ID {
			return "", errors.New("admission reservations are daemon-internal")
		}
	}
	return held, nil
}

// FinishResourceRelease clears the durable cleanup marker only after the broker
// has retired the previous admission. IDs are never reused for a replacement.
func (g *PromptAuthorityGate) FinishResourceRelease(ctx context.Context, db *sql.DB, task, id string, broker *resourcebroker.Broker) error {
	if err := broker.CancelPrepared(task, id); err != nil {
		return err
	}
	return g.editEmployee(ctx, db, "", task, func(_ *sql.Conn, _, employee planFields) error {
		if !continuityPresent(employee["resourceRelease"]) {
			return nil
		}
		current, err := continuityUUID(employee, "resourceRelease")
		if err != nil {
			return err
		}
		if current == id {
			delete(employee, "resourceRelease")
		}
		return nil
	})
}
