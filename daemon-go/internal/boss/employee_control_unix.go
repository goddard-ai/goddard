//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
)

func (g *PromptAuthorityGate) SetEmployeePurpose(ctx context.Context, db *sql.DB, caller, task, purpose string) error {
	if purpose != "building" && purpose != "helping" {
		return errors.New("unknown employee purpose")
	}
	return g.editEmployee(ctx, db, caller, task, func(_ planFields, employee planFields) error {
		employee["purpose"], _ = json.Marshal(purpose)
		return nil
	})
}

// Authority and target may both change during rotation or retirement. Resolve
// them in the transaction that writes the edit, including for retired targets.
func (g *PromptAuthorityGate) editEmployee(ctx context.Context, db *sql.DB, caller, task string, edit func(planFields, planFields) error) error {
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
				if err = edit(state, employee); err != nil {
					return err
				}
				employees[i], err = json.Marshal(employee)
				if err != nil {
					return err
				}
				state[group], err = json.Marshal(employees)
				if err != nil {
					return err
				}
				return saveRosterObservation(ctx, lease, conn, state, revision)
			}
		}
		return errors.New("not a Boss employee")
	})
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
