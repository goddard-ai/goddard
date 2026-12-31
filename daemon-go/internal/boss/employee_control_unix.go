//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"time"
)

func (g *PromptAuthorityGate) SetEmployeePurpose(ctx context.Context, db *sql.DB, caller, task, purpose string) error {
	if purpose != "building" && purpose != "helping" {
		return errors.New("unknown employee purpose")
	}
	return g.editEmployee(ctx, db, caller, task, func(_ *sql.Conn, _ planFields, employee planFields) error {
		employee["purpose"], _ = json.Marshal(purpose)
		return nil
	})
}

// Authority and target may both change during rotation or retirement. Resolve
// them in the transaction that writes the edit, including for retired targets.
func (g *PromptAuthorityGate) editEmployee(ctx context.Context, db *sql.DB, caller, task string, edit func(*sql.Conn, planFields, planFields) error) error {
	lease, err := g.TryObserve()
	if err != nil {
		return err
	}
	defer lease.Close()
	conn, err := db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	return queueAttemptTransaction(ctx, conn, func() error {
		return lease.editEmployeeInTransaction(ctx, conn, caller, task, edit)
	})
}

func (lease *PromptAuthorityLease) editEmployeeInTransaction(ctx context.Context, conn *sql.Conn, caller, task string, edit func(*sql.Conn, planFields, planFields) error) error {
	if err := lease.owner.ValidateBossConnection(ctx, conn); err != nil {
		return err
	}
	raw, revision, err := ReadSnapshotInTransaction(ctx, conn)
	if err != nil {
		return err
	}
	state, err := continuityObject(raw)
	if err != nil {
		return err
	}
	for _, group := range []string{"employees", "retiredEmployees"} {
		employees, err := continuityArray(state, group)
		if err != nil {
			return err
		}
		for i, entry := range employees {
			employee, err := continuityObject(entry)
			if err != nil {
				return err
			}
			id, err := continuityUUID(employee, "sessionId")
			if err != nil {
				return err
			}
			if id != task {
				continue
			}
			if caller != "" {
				if err = lease.requireControl(ctx, conn, state, employee, caller); err != nil {
					return err
				}
			}
			wasQueued := string(employee["state"]) == `"queued"`
			if err = edit(conn, state, employee); err != nil {
				return err
			}
			employees[i], err = json.Marshal(employee)
			if err != nil {
				return err
			}
			// A revived retired employee must become visible to admission
			// in the same roster write as the new ticket.
			if group == "retiredEmployees" && !wasQueued && string(employee["state"]) == `"queued"` {
				active, err := continuityArray(state, "employees")
				if err != nil {
					return err
				}
				state["employees"], err = json.Marshal(append(active, employees[i]))
				if err != nil {
					return err
				}
				employees = append(employees[:i], employees[i+1:]...)
			}
			state[group], err = json.Marshal(employees)
			if err != nil {
				return err
			}
			return saveRosterObservation(ctx, lease, conn, state, revision)
		}
	}
	return errors.New("not a Boss employee")
}

func (l *PromptAuthorityLease) requireControl(ctx context.Context, conn *sql.Conn, state, target planFields, caller string) error {
	const denied = "only the boss or this employee's supervisor can control it"
	role, _, err := ReadPromptRolesInTransaction(ctx, conn, caller, caller)
	if err != nil {
		return err
	}
	if role.BossPrincipal() {
		return l.EnsureCoordinatorInTransaction(ctx, conn, caller)
	}
	if !role.Employee {
		return errors.New(denied)
	}
	principal, err := lookupAssignmentEmployee(state, caller, false)
	if err != nil {
		return err
	}
	if err = verifyEmployeeGrant(ctx, principal); err != nil {
		return err
	}
	expired, err := bossEmployeeExpired(principal)
	if err != nil {
		return err
	}
	moving, err := bossBoolDefault(principal, "workspaceTransition")
	if err != nil {
		return err
	}
	if expired || moving || string(principal["state"]) == `"finishing"` {
		return errors.New("inactive supervisor cannot control an employee")
	}
	supervisor, err := optionalPlanUUID(target, "supervisorId")
	if err != nil {
		return err
	}
	if supervisor != caller {
		return l.EnsureBossAuthorityInTransaction(ctx, conn, caller, denied)
	}
	var active bool
	if err = conn.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=? AND archived_at IS NULL AND boss_managed=1)", caller).Scan(&active); err != nil {
		return err
	}
	if !active {
		return errors.New(denied)
	}
	return nil
}

// SetEmployeePlan reports whether a live runtime must be retired. The caller
// holds the task lifecycle through retirement.
func (g *PromptAuthorityGate) SetEmployeePlan(ctx context.Context, db *sql.DB, caller, task string, action planFields, blockers *PlanBlockers) (bool, error) {
	retire := false
	var blocked *planBlocker
	err := g.editEmployee(ctx, db, caller, task, func(_ *sql.Conn, state, employee planFields) error {
		var err error
		retire, err = retagEmployeePlan(state, employee, action)
		if err != nil || !retire {
			return err
		}
		current, err := lookupAssignmentEmployee(state, task, false)
		if err != nil {
			return err
		}
		retire = current != nil && string(employee["state"]) != `"queued"`
		if !retire || !continuityPresent(employee["planReadiness"]) {
			return nil
		}
		blocked, err = blockChangedAuthority(employee, task)
		return err
	})
	if err == nil && blocked != nil {
		blockers.pending.Store(blocked.ready.Attempt, *blocked)
	}
	return retire && err == nil, err
}

func retagEmployeePlan(state, employee, action planFields) (bool, error) {
	if string(employee["workGoal"]) == `"assistant"` {
		return false, errors.New("an Assistant's workspace, permissions, provider, and plan are fixed")
	}
	raw, err := json.Marshal(state)
	if err != nil {
		return false, err
	}
	expired, err := bossEmployeeExpired(employee)
	if err != nil {
		return false, err
	}
	kind, err := planStringDefault(employee, "assignmentKind", "implementation")
	if err != nil {
		return false, err
	}
	planID, err := optionalPlanUUID(employee, "planId")
	if err != nil {
		return false, err
	}
	previousItem, err := optionalPlanUUID(employee, "itemId")
	if err != nil {
		return false, err
	}
	var previous *PlanBinding
	if continuityPresent(employee["planBinding"]) {
		if err = json.Unmarshal(employee["planBinding"], &previous); err != nil {
			return false, err
		}
	}
	_, setPlan := action["plan"]
	if setPlan {
		planID = ""
		ref, err := optionalPlanString(action, "plan")
		if err != nil {
			return false, err
		}
		if ref != nil {
			plans, err := continuityArray(state, "planning")
			if err != nil {
				return false, err
			}
			_, plan, err := findPlan(plans, *ref)
			if err != nil {
				return false, err
			}
			planID, err = continuityUUID(plan, "id")
			if err != nil {
				return false, err
			}
		}
	}
	attached, err := attachedAssignmentPlan(state, employee, false)
	if err != nil {
		return false, err
	}
	if planID == "" {
		planID = attached
	}
	itemID := previousItem
	if _, ok := action["item"]; ok || setPlan {
		itemID, err = optionalPlanUUID(action, "item")
		if err != nil {
			return false, err
		}
	}
	if itemID != "" && planID == "" {
		return false, errors.New("setPlan needs a plan before it can link an item")
	}
	optional := func(id string) *string {
		if id == "" {
			return nil
		}
		return &id
	}
	candidate := make(planFields, len(employee))
	for key, value := range employee {
		candidate[key] = value
	}
	candidate["planId"], _ = json.Marshal(optional(planID))
	candidate["itemId"], _ = json.Marshal(optional(itemID))
	validate := func() error {
		entry, err := json.Marshal(candidate)
		if err != nil {
			return err
		}
		return ValidateEmployeePlanBinding(raw, entry, false)
	}
	binding := previous
	// Only explicit intake can replace an expired binding. Item edits on a
	// live assignment must not silently grant access to a newer approval.
	if previous == nil || (expired && setPlan) {
		if !expired && !setPlan && planID != "" {
			if err = validate(); err != nil {
				return false, err
			}
		}
		binding, err = SelectPlanBinding(raw, optional(planID), optional(attached), optional(itemID), &kind)
		if err != nil {
			return false, err
		}
		candidate["planBinding"], _ = json.Marshal(binding)
	}
	if err = validate(); err != nil {
		return false, err
	}
	for _, key := range []string{"planId", "itemId", "planBinding"} {
		if candidate[key] != nil {
			employee[key] = candidate[key]
		}
	}
	return kind == "implementation" && binding != nil && (previous == nil || *previous != *binding || itemID != previousItem), nil
}

// Each subsequent employee prompt reads its persona from the current roster.
// Keep the assignment's original grants, pins and icon.
func (g *PromptAuthorityGate) SetEmployeePersona(ctx context.Context, db *sql.DB, caller, task string, persona *string) error {
	return g.editEmployee(ctx, db, caller, task, func(_ *sql.Conn, state, employee planFields) error {
		lifecycle, err := planStringDefault(employee, "state", "working")
		if err != nil {
			return err
		}
		switch lifecycle {
		case "dispatching":
			return errors.New("employee is dispatching — retry once it is working")
		case "finishing":
			return errors.New("employee is finishing; summon a fresh employee")
		}
		id, err := optionalPlanUUID(state, "employeePersonaId")
		if err != nil {
			return err
		}
		if id == "" {
			return errors.New("the Employee base persona is unresolved — several saved personas could be the default, so employees cannot dispatch until the human chooses the base in Settings → Boss → Personas")
		}
		if persona != nil {
			id = *persona
		}
		owner, err := optionalPlanUUID(state, "personaId")
		if err != nil {
			return err
		}
		if id == owner {
			return errors.New("the Boss persona cannot be assigned to an employee")
		}
		personas, err := continuityArray(state, "personas")
		if err != nil {
			return err
		}
		for _, raw := range personas {
			row, err := continuityObject(raw)
			if err != nil {
				return err
			}
			candidate, err := continuityUUID(row, "id")
			if err != nil {
				return err
			}
			if id == candidate {
				employee["personaId"], _ = json.Marshal(id)
				return nil
			}
		}
		return errors.New("unknown persona")
	})
}

func blockChangedAuthority(employee planFields, task string) (*planBlocker, error) {
	var ready deliveryReadiness
	if err := json.Unmarshal(employee["planReadiness"], &ready); err != nil {
		return nil, err
	}
	if ready.Phase != "delivered" || !ready.Delivered || ready.Failure != nil {
		return nil, nil
	}
	// Fence follow-ups in the same commit as the changed assignment. The
	// provider stop happens after commit and may need recovery.
	report := planBlocker{task: task, ready: ready, failure: PlanBindingError{Kind: "bindingChanged", Detail: "Implementation blocked: assignment authority changed. Resolve the binding or grants, then retry."}}
	changed, err := report.apply(employee, time.Now().Unix())
	if changed {
		return &report, nil
	}
	return nil, err
}
