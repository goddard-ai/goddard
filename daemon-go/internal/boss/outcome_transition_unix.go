//go:build darwin || linux

package boss

import (
	"encoding/json"
	"errors"
	"fmt"
	"strings"
)

func transitionOutcome(state, row, op planFields, id, kind, actor string, now uint64) error {
	current, err := planStringDefault(row, "state", "open")
	if err != nil {
		return err
	}
	var next, evidence string
	if kind == "resolveHandoff" {
		if current != "open" {
			return fmt.Errorf("outcome %s is %s; reopen it before resolving its handoffs", id, current)
		}
		complete, text, err := resolveHandoff(state, row, op, id, now)
		if err != nil || !complete {
			return err
		}
		next, evidence = "completed", text
	} else {
		next, err = continuityRequired[string](op, "state")
		if err != nil {
			return err
		}
		if next == current {
			return fmt.Errorf("outcome %s is already %s", id, current)
		}
		closing := current == "open" && (next == "completed" || next == "cancelled")
		reopening := (current == "completed" || current == "cancelled") && next == "open"
		if !closing && !reopening {
			return fmt.Errorf("outcome %s is %s; reopen it before setting another state", id, current)
		}
		if continuityPresent(op["evidence"]) {
			evidence, err = continuityRequired[string](op, "evidence")
			if err != nil {
				return err
			}
		}
		if err = releaseOutcomeFinishers(state, id); err != nil {
			return err
		}
	}
	if next == "completed" {
		evidence = strings.TrimSpace(evidence)
		if evidence == "" {
			return errors.New("completing an outcome requires recorded evidence")
		}
		handoffs, err := continuityArray(row, "handoffs")
		if err != nil {
			return err
		}
		pending := 0
		for _, raw := range handoffs {
			handoff, err := continuityObject(raw)
			if err != nil {
				return err
			}
			if !continuityPresent(handoff["resolution"]) {
				pending++
			}
		}
		if pending != 0 {
			suffix := "s"
			if pending == 1 {
				suffix = ""
			}
			return fmt.Errorf("outcome %s has %d unresolved handoff%s", id, pending, suffix)
		}
		row["evidence"], _ = json.Marshal(evidence)
		row["completedAt"], _ = json.Marshal(now)
	}
	delete(row, "completionConflict")
	if err = recordPlanTransition(row, "state", next, actor, int64(now)); err != nil {
		return err
	}
	if next == "open" {
		return nil
	}
	return markOutcomeStops(state, id, next == "cancelled")
}

func resolveHandoff(state, row, op planFields, outcome string, now uint64) (bool, string, error) {
	id, err := continuityUUID(op, "handoff")
	if err != nil {
		return false, "", err
	}
	records, err := continuityArray(row, "handoffs")
	if err != nil {
		return false, "", err
	}
	for i, raw := range records {
		record, err := continuityObject(raw)
		if err != nil {
			return false, "", err
		}
		key, err := continuityUUID(record, "id")
		if err != nil {
			return false, "", err
		}
		if key != id {
			continue
		}
		if continuityPresent(record["resolution"]) {
			return false, "", fmt.Errorf("handoff %s is already resolved", id)
		}
		decision, err := continuityObject(op["decision"])
		if err != nil {
			return false, "", err
		}
		kind, err := continuityRequired[string](decision, "type")
		if err != nil {
			return false, "", err
		}
		saved := map[string]string{"type": kind}
		switch kind {
		case "assign":
			session, err := continuityUUID(decision, "assignment")
			if err != nil {
				return false, "", err
			}
			employee, err := lookupAssignmentEmployee(state, session, true)
			if err != nil {
				return false, "", err
			}
			linked, err := employeeOutcome(employee)
			if err != nil {
				return false, "", err
			}
			if linked != outcome {
				return false, "", fmt.Errorf("assigned employee %s has no assignment on outcome %s", session, outcome)
			}
			saved["assignment"] = session
		case "completeOutcome":
			text, err := continuityRequired[string](decision, "evidence")
			if err != nil {
				return false, "", err
			}
			if strings.TrimSpace(text) == "" {
				return false, "", errors.New("completing a task requires recorded evidence")
			}
			saved["evidence"] = text
		case "dismiss":
		default:
			return false, "", errors.New("invalid handoff decision")
		}
		record["resolution"], err = json.Marshal(map[string]any{"decision": saved, "at": now})
		if err != nil {
			return false, "", err
		}
		records[i], err = json.Marshal(record)
		if err != nil {
			return false, "", err
		}
		row["handoffs"], err = json.Marshal(records)
		return kind == "completeOutcome", saved["evidence"], err
	}
	return false, "", fmt.Errorf("unknown handoff %s", id)
}

func employeeOutcome(employee planFields) (string, error) {
	if !continuityPresent(employee["assignment"]) {
		return "", nil
	}
	assignment, err := continuityObject(employee["assignment"])
	if err != nil {
		return "", err
	}
	return continuityUUID(assignment, "outcomeId")
}

// Persist the same stop markers the queue worker recovers after a crash.
// No provider or broker teardown occurs until the parent change commits.
func markOutcomeStops(state planFields, outcome string, cancel bool) error {
	employees, err := continuityArray(state, "employees")
	if err != nil {
		return err
	}
	changed := false
	for i, raw := range employees {
		employee, err := continuityObject(raw)
		if err != nil {
			return err
		}
		linked, err := employeeOutcome(employee)
		if err != nil {
			return err
		}
		if linked != outcome {
			continue
		}
		expired, err := bossEmployeeExpired(employee)
		if err != nil {
			return err
		}
		cancelled, err := bossBoolDefault(employee, "cancelled")
		if err != nil {
			return err
		}
		if expired || cancelled {
			continue
		}
		lifecycle, err := planStringDefault(employee, "state", "working")
		if err != nil {
			return err
		}
		if lifecycle == "queued" {
			if !continuityPresent(employee["ticket"]) {
				if cancel {
					return errors.New("queued Boss employee lacks its ticket")
				}
				continue
			}
			employee["cancelled"] = json.RawMessage("true")
		} else if cancel {
			if _, err = prepareActiveEmployeeStop(employee); err != nil {
				return err
			}
		} else {
			continue
		}
		employees[i], err = json.Marshal(employee)
		if err != nil {
			return err
		}
		changed = true
	}
	if changed {
		state["employees"], err = json.Marshal(employees)
	}
	return err
}

func releaseOutcomeFinishers(state planFields, outcome string) error {
	chains, err := continuityArray(state, "chains")
	if err != nil {
		return err
	}
	changed := false
	for i, raw := range chains {
		chain, err := continuityObject(raw)
		if err != nil {
			return err
		}
		request, err := continuityObject(chain["request"])
		if err != nil {
			return err
		}
		linked, err := continuityUUID(request, "outcomeId")
		if err != nil {
			return err
		}
		if linked == outcome {
			chain["finisherReserved"] = json.RawMessage("false")
			chains[i], err = json.Marshal(chain)
			if err != nil {
				return err
			}
			changed = true
		}
	}
	if changed {
		state["chains"], err = json.Marshal(chains)
	}
	return err
}
