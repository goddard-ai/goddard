package boss

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
)

// PlanBindingError is the Rust plan contract rejection returned to clients.
type PlanBindingError struct {
	Kind   string `json:"kind"`
	Detail string `json:"detail"`
}

func (e *PlanBindingError) Error() string   { return e.Detail }
func planFailure(kind, detail string) error { return &PlanBindingError{Kind: kind, Detail: detail} }

// ValidateEmployeePlanBinding checks the accepted plan authority for one
// employee. The caller must first validate the complete BossState and employee
// wire shapes, and keep their snapshot stable until the dependent dispatch
// commit. This check does not validate resource claims, runtime authority,
// assignment readiness, or the other scheduler gates.
func ValidateEmployeePlanBinding(rawState, rawEmployee json.RawMessage, revival bool) error {
	state, err := continuityObject(rawState)
	if err != nil {
		return err
	}
	employee, err := continuityObject(rawEmployee)
	if err != nil {
		return err
	}
	planID, err := optionalPlanUUID(employee, "planId")
	if err != nil {
		return err
	}
	itemID, err := optionalPlanUUID(employee, "itemId")
	if err != nil {
		return err
	}
	attached, err := attachedAssignmentPlan(state, employee, revival)
	if err != nil {
		return err
	}
	if !continuityPresent(employee["planBinding"]) {
		if planID != "" || itemID != "" || attached != "" {
			return planFailure("bindingChanged", "required plan has no accepted revision binding; explicitly reassign the work")
		}
		return nil
	}
	binding, err := continuityObject(employee["planBinding"])
	if err != nil {
		return err
	}
	bindingPlan, err := continuityUUID(binding, "planId")
	if err != nil {
		return err
	}
	owner, err := continuityUUID(binding, "ownerId")
	if err != nil {
		return err
	}
	revisionID, err := optionalPlanUUID(binding, "revisionId")
	if err != nil {
		return err
	}
	digest, err := optionalPlanString(binding, "contentDigest")
	if err != nil {
		return err
	}
	if planID != bindingPlan || (attached != "" && attached != bindingPlan) {
		return planFailure("bindingChanged", "assignment links conflict with the accepted plan; explicitly reassign the work")
	}
	identity, err := continuityObject(state["identity"])
	if err != nil {
		return err
	}
	stateOwner, err := continuityUUID(identity, "id")
	if err != nil {
		return err
	}
	if owner != stateOwner {
		return planFailure("conflict", "bound plan belongs to another owner")
	}
	plans, err := continuityArray(state, "planning")
	if err != nil {
		return err
	}
	var plan map[string]json.RawMessage
	for _, raw := range plans {
		entry, err := continuityObject(raw)
		if err != nil {
			return err
		}
		id, err := continuityUUID(entry, "id")
		if err != nil {
			return err
		}
		if id == bindingPlan {
			plan = entry
			break
		}
	}
	if plan == nil {
		return planFailure("missingPlan", "bound plan is missing; restore its record")
	}
	if !revival {
		outcome := "approved"
		if continuityPresent(plan["outcome"]) {
			outcome, err = continuityRequired[string](plan, "outcome")
		}
		if err != nil {
			return err
		}
		if outcome != "approved" && outcome != "completed" && outcome != "abandoned" {
			return errors.New("invalid plan outcome")
		}
		if continuityPresent(plan["finalizedAt"]) && outcome != "approved" {
			return planFailure("lifecycle", "plan is closed; reopen it before assigning work")
		}
		if itemID != "" {
			items, err := continuityArray(plan, "items")
			if err != nil {
				return err
			}
			var item map[string]json.RawMessage
			for _, raw := range items {
				entry, err := continuityObject(raw)
				if err != nil {
					return err
				}
				id, err := continuityUUID(entry, "id")
				if err != nil {
					return err
				}
				if id == itemID {
					item = entry
					break
				}
			}
			if item == nil {
				return planFailure("item", "item does not belong to the selected plan")
			}
			status, err := planStringDefault(item, "state", "toDo")
			if err != nil {
				return err
			}
			if status != "toDo" && status != "done" && status != "dropped" {
				return errors.New("invalid plan item state")
			}
			if status != "toDo" {
				return planFailure("item", "item is done or dropped; reopen it before assigning work")
			}
		}
	}
	kind, err := planStringDefault(employee, "assignmentKind", "implementation")
	if err != nil {
		return err
	}
	if kind != "implementation" && kind != "research" {
		return errors.New("invalid plan assignment kind")
	}
	if kind == "implementation" || revisionID != "" {
		_, err = approvedPlanContent(plan, stateOwner, bindingPlan, revisionID, digest)
		return err
	} else if digest != nil {
		return planFailure("integrity", "draft research binding has an unexpected approved digest")
	}
	return nil
}

func optionalPlanUUID(object map[string]json.RawMessage, key string) (string, error) {
	if !continuityPresent(object[key]) {
		return "", nil
	}
	return continuityUUID(object, key)
}
func optionalPlanString(object map[string]json.RawMessage, key string) (*string, error) {
	if !continuityPresent(object[key]) {
		return nil, nil
	}
	value, err := continuityRequired[string](object, key)
	if err != nil {
		return nil, err
	}
	return &value, nil
}
func planStringDefault(object map[string]json.RawMessage, key, fallback string) (string, error) {
	if _, ok := object[key]; !ok {
		return fallback, nil
	}
	return continuityRequired[string](object, key)
}

// Preview and dispatch verify the same immutable, human-approved snapshot.
func approvedPlanContent(plan map[string]json.RawMessage, stateOwner, bindingPlan, revisionID string, digest *string) (string, error) {
	if !continuityPresent(plan["finalizedAt"]) {
		return "", planFailure("unapproved", "plan is unapproved; obtain human approval or explicitly assign read-only research")
	}
	revisions, err := continuityArray(plan, "approvedRevisions")
	if err != nil {
		return "", err
	}
	if len(revisions) == 0 {
		return "", planFailure("legacyApproval", "legacy approval has no verified content; human reconfirmation must capture a new revision")
	}
	var revision map[string]json.RawMessage
	for _, raw := range revisions {
		entry, err := continuityObject(raw)
		if err != nil {
			return "", err
		}
		id, err := continuityUUID(entry, "id")
		if err != nil {
			return "", err
		}
		if revisionID != "" && id == revisionID {
			revision = entry
			break
		}
	}
	if revision == nil {
		return "", planFailure("integrity", "bound approved revision is missing; restore the exact revision")
	}
	review, err := continuityObject(revision["review"])
	if err != nil {
		return "", err
	}
	reviewOwner, err := continuityUUID(review, "ownerId")
	if err != nil {
		return "", err
	}
	reviewPlan, err := continuityUUID(review, "planId")
	if err != nil {
		return "", err
	}
	reviewDigest, err := continuityRequired[string](review, "contentDigest")
	if err != nil {
		return "", err
	}
	content, err := continuityRequired[string](revision, "content")
	if err != nil {
		return "", err
	}
	actor, err := continuityRequired[string](revision, "actor")
	if err != nil {
		return "", err
	}
	sum := sha256.Sum256([]byte(content))
	if reviewOwner != stateOwner || reviewPlan != bindingPlan || digest == nil || *digest != reviewDigest || hex.EncodeToString(sum[:]) != reviewDigest || actor != "user" {
		return "", planFailure("integrity", "approved revision identity or digest failed; restore the exact approved copy")
	}

	return content, nil
}

func attachedAssignmentPlan(state, employee map[string]json.RawMessage, revival bool) (string, error) {
	var attached string
	if continuityPresent(employee["assignment"]) {
		assignment, err := continuityObject(employee["assignment"])
		if err != nil {
			return "", err
		}
		outcomeID, err := continuityUUID(assignment, "outcomeId")
		if err != nil {
			return "", err
		}
		outcomes, err := continuityArray(state, "outcomes")
		if err != nil {
			return "", err
		}
		var outcome map[string]json.RawMessage
		for _, raw := range outcomes {
			entry, err := continuityObject(raw)
			if err != nil {
				return "", err
			}
			id, err := continuityUUID(entry, "id")
			if err != nil {
				return "", err
			}
			if id == outcomeID {
				outcome = entry
				break
			}
		}
		if outcome == nil {
			return "", planFailure("lifecycle", "assignment outcome is missing")
		}
		status, err := planStringDefault(outcome, "state", "open")
		if err != nil {
			return "", err
		}
		if status != "open" && status != "completed" && status != "cancelled" {
			return "", errors.New("invalid Boss outcome state")
		}
		if !revival && status != "open" {
			return "", planFailure("lifecycle", "assignment outcome is closed; reopen it before dispatch")
		}
		attached, err = optionalPlanUUID(outcome, "planId")
		if err != nil {
			return "", err
		}
	}
	return attached, nil
}
