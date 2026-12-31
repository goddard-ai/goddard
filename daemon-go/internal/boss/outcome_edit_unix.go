//go:build darwin || linux

package boss

import (
	"encoding/json"
	"errors"
	"fmt"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func editOutcome(state, op planFields, kind, actor string, now uint64) error {
	if kind == "createOutcome" {
		title, err := continuityRequired[string](op, "outcome")
		if err != nil {
			return err
		}
		criteria, err := planStringDefault(op, "successCriteria", "")
		if err != nil {
			return err
		}
		id, err := wireuuid.New()
		if err != nil {
			return err
		}
		return appendSummonOutcome(state, NewSummonOutcome{ID: id, Outcome: title, SuccessCriteria: criteria}, now)
	}
	id, err := continuityUUID(op, "outcome")
	if err != nil {
		return err
	}
	outcomes, err := continuityArray(state, "outcomes")
	if err != nil {
		return err
	}
	for index, raw := range outcomes {
		row, err := continuityObject(raw)
		if err != nil {
			return err
		}
		key, err := continuityUUID(row, "id")
		if err != nil {
			return err
		}
		if key != id {
			continue
		}
		switch kind {
		case "setOutcomeState", "resolveHandoff":
			if err = transitionOutcome(state, row, op, id, kind, actor, now); err != nil {
				return err
			}
		case "setOutcomeWaiting":
			if err = setOutcomeWaiting(row, op, now); err != nil {
				return err
			}
		case "attachPlan":
			ref, err := continuityRequired[string](op, "plan")
			if err != nil {
				return err
			}
			plans, err := continuityArray(state, "planning")
			if err != nil {
				return err
			}
			_, plan, err := findPlan(plans, ref)
			if err != nil {
				return err
			}
			status, err := planStringDefault(plan, "outcome", "approved")
			if err != nil {
				return err
			}
			if !continuityPresent(plan["finalizedAt"]) || status != "approved" {
				return fmt.Errorf("plan %s is not an approved open plan", plan["planFile"])
			}
			planID, err := continuityUUID(plan, "id")
			if err != nil {
				return err
			}
			row["planId"], _ = json.Marshal(planID)
		default:
			return errors.New("invalid outcome edit")
		}
		row["lastActivityAt"], _ = json.Marshal(now)
		outcomes[index], err = json.Marshal(row)
		if err != nil {
			return err
		}
		state["outcomes"], err = json.Marshal(outcomes)
		return err
	}
	return fmt.Errorf("unknown outcome %s", id)
}

// A wait and a snooze are replaced together. The daemon supplies the stamp
// because attention evidence is ordered against the time this edit commits.
func setOutcomeWaiting(row, op planFields, now uint64) error {
	delete(row, "waiting")
	delete(row, "snoozedUntil")
	if continuityPresent(op["snoozedUntil"]) {
		until, err := continuityRequired[uint64](op, "snoozedUntil")
		if err != nil {
			return err
		}
		row["snoozedUntil"], _ = json.Marshal(until)
	}
	if !continuityPresent(op["waiting"]) {
		return nil
	}
	wait, err := continuityObject(op["waiting"])
	if err != nil {
		return err
	}
	kind, err := continuityRequired[string](wait, "type")
	if err != nil {
		return err
	}
	if continuityPresent(wait["recordedAt"]) {
		if _, err := continuityRequired[uint64](wait, "recordedAt"); err != nil {
			return err
		}
	}
	entry := map[string]any{"type": kind, "recordedAt": now}
	switch kind {
	case "until":
		entry["at"], err = continuityRequired[uint64](wait, "at")
	case "dependency":
		entry["note"], err = continuityRequired[string](wait, "note")
	default:
		return errors.New("invalid outcome wait")
	}
	if err != nil {
		return err
	}
	row["waiting"], err = json.Marshal(entry)
	return err
}
