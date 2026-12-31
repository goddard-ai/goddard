package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"slices"
	"strconv"
)

// A grant follows one live employee ticket. Mutable composer receipts are
// deliberately excluded from the identity so an ordinary steer cannot revoke it.
type employeeAssignment struct {
	supervisor, reservation string
	generation              uint64
}

func permissionEmployee(raw json.RawMessage, task string) (map[string]json.RawMessage, error) {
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
			return nil, errors.New("ambiguous employee permission")
		}
		current = employee
	}
	if current == nil || !continuityPresent(current["permissions"]) {
		return nil, nil
	}
	return current, nil
}

func readComputerGrant(raw json.RawMessage, task string) (*employeeAssignment, error) {
	current, err := permissionEmployee(raw, task)
	if err != nil || current == nil {
		return nil, err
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
	return activeEmployeeAssignment(current)
}

func activeEmployeeAssignment(current map[string]json.RawMessage) (*employeeAssignment, error) {
	if employeeRestartPending(current) {
		return nil, nil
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
	// A resource swap changes the broker claim without changing the assignment.
	fields, err := continuityObject(current["ticket"])
	if err != nil {
		return nil, err
	}
	if continuityPresent(fields["assignmentReservation"]) {
		ticket.Reservation, err = continuityUUID(fields, "assignmentReservation")
		if err != nil {
			return nil, err
		}
	}
	return &employeeAssignment{supervisor, ticket.Reservation, ticket.Generation}, nil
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

func integrationAssignment(raw json.RawMessage, task string) (string, []string, error) {
	employee, err := permissionEmployee(raw, task)
	if err != nil || employee == nil {
		return "ungranted", nil, err
	}
	if !continuityPresent(employee["permissions"]) {
		return "ungranted", nil, nil
	}
	permissions, err := continuityObject(employee["permissions"])
	if err != nil {
		return "", nil, err
	}
	if !continuityPresent(permissions["integrationIds"]) {
		return "ungranted", nil, nil
	}
	ids, err := continuityRequired[[]string](permissions, "integrationIds")
	if err != nil || len(ids) == 0 {
		return "ungranted", nil, err
	}
	assignment, err := activeEmployeeAssignment(employee)
	if err != nil || assignment == nil {
		return "ungranted", nil, err
	}
	key := assignment.supervisor + "/" + assignment.reservation + "/" + strconv.FormatUint(assignment.generation, 10)
	return key, ids, nil
}

// EmployeeIntegrations binds the launch whitelist to a single assignment.
// The proxy also checks the live roster, so revocations apply between calls.
func EmployeeIntegrations(ctx context.Context, db *sql.DB, task string) (string, []string, func(context.Context, string) bool, error) {
	raw, _, err := ReadSnapshot(ctx, db)
	if err != nil {
		return "", nil, nil, err
	}
	key, ids, err := integrationAssignment(raw, task)
	if err != nil {
		return "", nil, nil, err
	}
	return key, ids, func(ctx context.Context, id string) bool {
		snapshot, _, err := ReadSnapshot(ctx, db)
		if err != nil {
			return false
		}
		current, grants, err := integrationAssignment(snapshot, task)
		return err == nil && current == key && slices.Contains(ids, id) && slices.Contains(grants, id)
	}, nil
}

func employeeRestartPending(employee map[string]json.RawMessage) bool {
	return continuityPresent(employee["workspaceChange"]) || continuityPresent(employee["permissionTransition"]) || continuityPresent(employee["modelTransition"])
}
