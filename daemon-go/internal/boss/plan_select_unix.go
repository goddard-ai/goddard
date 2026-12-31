//go:build darwin || linux

package boss

import (
	"encoding/json"
	"errors"
)

type PlanBinding struct {
	OwnerID       string `json:"ownerId"`
	PlanID        string `json:"planId"`
	RevisionID    string `json:"revisionId,omitempty"`
	ContentDigest string `json:"contentDigest,omitempty"`
}

// SelectPlanBinding resolves an intake request against one roster version.
// Reuse the dispatch validator so draft, revision and item rules agree at
// selection and at the eventual queue transition.
func SelectPlanBinding(raw json.RawMessage, explicit, attached, item, kind *string) (*PlanBinding, error) {
	if explicit == nil && attached == nil {
		if item != nil {
			return nil, planFailure("item", "item requires an explicit or attached plan")
		}
		return nil, nil
	}
	state, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	plans, err := continuityArray(state, "planning")
	if err != nil {
		return nil, err
	}
	var plan planFields
	if explicit != nil {
		_, plan, err = findPlan(plans, *explicit)
		if err != nil {
			var missing *PlanBindingError
			if errors.As(err, &missing) && missing.Kind == "missingPlan" {
				return nil, planFailure("missingPlan", "explicit plan is missing; select a plan")
			}
			return nil, err
		}
	} else {
		for _, entry := range plans {
			fields, err := continuityObject(entry)
			if err != nil {
				return nil, err
			}
			id, err := continuityUUID(fields, "id")
			if err != nil {
				return nil, err
			}
			if id == *attached {
				plan = fields
				break
			}
		}
		if plan == nil {
			return nil, planFailure("missingPlan", "attached plan is missing; select a plan")
		}
	}
	id, err := continuityUUID(plan, "id")
	if err != nil {
		return nil, err
	}
	if attached != nil && id != *attached {
		return nil, planFailure("conflict", "explicit plan conflicts with the outcome's attached plan; correct the selection")
	}
	identity, err := continuityObject(state["identity"])
	if err != nil {
		return nil, err
	}
	owner, err := continuityUUID(identity, "id")
	if err != nil {
		return nil, err
	}
	binding := PlanBinding{PlanID: id, OwnerID: owner}
	revisions, err := continuityArray(plan, "approvedRevisions")
	if err != nil {
		return nil, err
	}
	if len(revisions) > 0 {
		last, err := continuityObject(revisions[len(revisions)-1])
		if err != nil {
			return nil, err
		}
		binding.RevisionID, err = continuityUUID(last, "id")
		if err != nil {
			return nil, err
		}
		review, err := continuityObject(last["review"])
		if err != nil {
			return nil, err
		}
		binding.ContentDigest, err = continuityRequired[string](review, "contentDigest")
		if err != nil {
			return nil, err
		}
	}
	candidate := map[string]any{"planId": id, "planBinding": binding, "itemId": item}
	if kind != nil {
		candidate["assignmentKind"] = *kind
	}
	employee, err := json.Marshal(candidate)
	if err != nil {
		return nil, err
	}
	if err = ValidateEmployeePlanBinding(raw, employee, false); err != nil {
		return nil, err
	}
	return &binding, nil
}
