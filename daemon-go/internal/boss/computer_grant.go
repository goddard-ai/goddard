package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
)

// A grant follows one live employee ticket. Mutable composer receipts are
// deliberately excluded from the identity so an ordinary steer cannot revoke it.
type employeeComputerGrant struct {
	supervisor, reservation string
	generation              uint64
}

func readComputerGrant(raw json.RawMessage, task string) (*employeeComputerGrant, error) {
	role, _, err := decodePromptRoles(raw, [2]string{task, task})
	if err != nil {
		return nil, err
	}
	if !role.Employee || role.RetiredEmployee || role.BossPrincipal() || role.Counsel {
		return nil, nil
	}
	state, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	employees, err := continuityArray(state, "employees")
	if err != nil {
		return nil, err
	}
	var current map[string]json.RawMessage
	for _, data := range employees {
		employee, err := continuityObject(data)
		if err != nil {
			return nil, err
		}
		id, err := continuityUUID(employee, "sessionId")
		if err != nil {
			return nil, err
		}
		if id != task {
			continue
		}
		if current != nil {
			return nil, errors.New("ambiguous employee computer permission")
		}
		current = employee
	}
	if current == nil || !continuityPresent(current["permissions"]) {
		return nil, nil
	}
	permissions, err := continuityObject(current["permissions"])
	if err != nil {
		return nil, err
	}
	allowed, err := bossBoolDefault(permissions, "computerUse")
	if err != nil || !allowed {
		return nil, err
	}
	goal, err := planStringDefault(current, "workGoal", "errand")
	if err != nil || goal == "assistant" {
		return nil, err
	}
	lifecycle, err := planStringDefault(current, "state", "working")
	if err != nil || lifecycle != "working" && lifecycle != "dispatching" {
		return nil, err
	}
	for _, name := range []string{"expired", "cancelled", "workspaceTransition"} {
		blocked, err := bossBoolDefault(current, name)
		if err != nil || blocked {
			return nil, err
		}
	}
	supervisor, err := continuityUUID(current, "supervisorId")
	if err != nil {
		return nil, err
	}
	ticket, err := ticketDispatchIdentity(current["ticket"])
	if err != nil {
		return nil, err
	}
	return &employeeComputerGrant{supervisor, ticket.Reservation, ticket.Generation}, nil
}

// EmployeeComputerAuthority captures the assignment from the launch snapshot
// and rechecks it before each operation, including browser follow-up actions.
func EmployeeComputerAuthority(db *sql.DB, raw json.RawMessage, task string) (func(context.Context) error, error) {
	expected, err := readComputerGrant(raw, task)
	if err != nil || expected == nil {
		return nil, err
	}
	return func(ctx context.Context) error {
		snapshot, _, err := ReadSnapshot(ctx, db)
		if err != nil {
			return err
		}
		current, err := readComputerGrant(snapshot, task)
		if err != nil || current == nil || *current != *expected {
			return errors.New("employee computer permission is no longer active")
		}
		return nil
	}, nil
}
