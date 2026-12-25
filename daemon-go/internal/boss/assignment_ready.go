package boss

import (
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// AssignmentWaitError reports the Rust scheduler's outcome readiness hold.
type AssignmentWaitError struct{ Finisher bool }

func (e *AssignmentWaitError) Error() string {
	if e.Finisher {
		return "waiting for the outcome's remaining work and handoff decisions"
	}
	return "waiting on prerequisite assignments"
}

// AssignmentReady mirrors the Rust admission readiness projection. Callers must
// validate the complete BossState and employee wire shapes first and recheck the
// same snapshot at admission; this projection alone grants no launch authority.
// Revival admissions skip this first-dispatch ordering gate.
func AssignmentReady(rawState, rawEmployee json.RawMessage) (bool, error) {
	state, err := continuityObject(rawState)
	if err != nil {
		return false, err
	}
	employee, err := continuityObject(rawEmployee)
	if err != nil {
		return false, err
	}
	if !continuityPresent(employee["assignment"]) {
		return true, nil
	}
	assignment, err := continuityObject(employee["assignment"])
	if err != nil {
		return false, err
	}
	outcomeID, err := continuityUUID(assignment, "outcomeId")
	if err != nil {
		return false, err
	}
	outcomes, err := continuityArray(state, "outcomes")
	if err != nil {
		return false, err
	}
	var outcome map[string]json.RawMessage
	for _, raw := range outcomes {
		entry, err := continuityObject(raw)
		if err != nil {
			return false, err
		}
		id, err := continuityUUID(entry, "id")
		if err != nil {
			return false, err
		}
		if id == outcomeID {
			outcome = entry
			break
		}
	}
	// Rust's projection treats a missing outcome as ready; plan validation
	// independently rejects the missing assignment outcome before admission.
	if outcome == nil {
		return true, nil
	}
	status, err := planStringDefault(outcome, "state", "open")
	if err != nil {
		return false, err
	}
	if status != "open" && status != "completed" && status != "cancelled" {
		return false, errors.New("invalid Boss outcome state")
	}
	if status != "open" {
		return false, nil
	}
	finisher, err := bossBoolDefault(assignment, "finishesOutcome")
	if err != nil {
		return false, err
	}
	if finisher {
		handoffs, err := continuityArray(outcome, "handoffs")
		if err != nil {
			return false, err
		}
		for _, raw := range handoffs {
			handoff, err := continuityObject(raw)
			if err != nil {
				return false, err
			}
			if !continuityPresent(handoff["resolution"]) {
				return false, nil
			}
		}
	}
	current, err := continuityArray(state, "employees")
	if err != nil {
		return false, err
	}
	retired, err := continuityArray(state, "retiredEmployees")
	if err != nil {
		return false, err
	}
	roster := append(current, retired...)
	if finisher {
		session, err := continuityUUID(employee, "sessionId")
		if err != nil {
			return false, err
		}
		for _, raw := range roster {
			sibling, err := continuityObject(raw)
			if err != nil {
				return false, err
			}
			id, err := continuityUUID(sibling, "sessionId")
			if err != nil {
				return false, err
			}
			if id == session || !continuityPresent(sibling["assignment"]) {
				continue
			}
			otherAssignment, err := continuityObject(sibling["assignment"])
			if err != nil {
				return false, err
			}
			otherOutcome, err := continuityUUID(otherAssignment, "outcomeId")
			if err != nil {
				return false, err
			}
			if otherOutcome != outcomeID {
				continue
			}
			expired, err := bossEmployeeExpired(sibling)
			if err != nil {
				return false, err
			}
			cancelled, err := bossBoolDefault(sibling, "cancelled")
			if err != nil {
				return false, err
			}
			if !expired && !cancelled {
				return false, nil
			}
		}
		return true, nil
	}
	prerequisites, err := continuityArray(assignment, "prerequisites")
	if err != nil {
		return false, err
	}
	for _, rawID := range prerequisites {
		var value string
		if err := json.Unmarshal(rawID, &value); err != nil {
			return false, err
		}
		id, err := wireuuid.Normalize(value)
		if err != nil {
			return false, err
		}
		var found map[string]json.RawMessage
		for _, raw := range roster {
			sibling, err := continuityObject(raw)
			if err != nil {
				return false, err
			}
			siblingID, err := continuityUUID(sibling, "sessionId")
			if err != nil {
				return false, err
			}
			if siblingID == id {
				found = sibling
				break
			}
		}
		if found == nil {
			return false, nil
		}
		succeeded, err := bossAssignmentSucceeded(found)
		if err != nil || !succeeded {
			return false, err
		}
	}
	return true, nil
}

func bossBoolDefault(object map[string]json.RawMessage, key string) (bool, error) {
	if _, ok := object[key]; !ok {
		return false, nil
	}
	return continuityRequired[bool](object, key)
}
func bossEmployeeExpired(employee map[string]json.RawMessage) (bool, error) {
	state, err := planStringDefault(employee, "state", "working")
	if err != nil {
		return false, err
	}
	if state != "working" && state != "queued" && state != "dispatching" && state != "finishing" && state != "expired" {
		return false, errors.New("invalid Boss employee lifecycle")
	}
	legacy, err := bossBoolDefault(employee, "expired")
	if err != nil {
		return false, err
	}
	return state == "expired" || legacy, nil
}
func bossAssignmentSucceeded(employee map[string]json.RawMessage) (bool, error) {
	expired, err := bossEmployeeExpired(employee)
	if err != nil || !expired {
		return false, err
	}
	cancelled, err := bossBoolDefault(employee, "cancelled")
	if err != nil || cancelled {
		return false, err
	}
	if continuityPresent(employee["blocker"]) {
		return false, nil
	}
	if !continuityPresent(employee["expiry"]) {
		return true, nil
	}
	expiry, err := continuityObject(employee["expiry"])
	if err != nil {
		return false, err
	}
	cause, err := continuityRequired[string](expiry, "cause")
	if err != nil {
		return false, err
	}
	switch cause {
	case "finished":
		return true, nil
	case "failed", "exitedMidTurn", "exitedIdle", "parkedWork", "unansweredAsk", "stopped", "restarted":
		return false, nil
	default:
		return false, errors.New("invalid Boss employee expiry cause")
	}
}
