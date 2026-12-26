package boss

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// PromptRole describes only durable Boss roster membership. It is not an
// authorization decision: rotation aliases, lifecycle, settings, and target
// state must also be fenced by the caller.
type PromptRole struct {
	Boss, Counsel, Planning, Employee, RetiredEmployee bool
}

func (r PromptRole) Managed() bool                  { return r.Boss || r.Counsel || r.Planning || r.Employee }
func (r PromptRole) BossPrincipal() bool            { return r.Boss || r.Planning }
func (r PromptRole) EmployeeIncludingRetired() bool { return r.Employee || r.RetiredEmployee }

// ReadPromptRolesInTransaction classifies two session IDs against a single
// Boss snapshot. The caller holds the write transaction until its dependent
// admission commits and must separately coordinate rotation journal changes.
// An uninitialized or malformed Boss store is not authority for admission.
func ReadPromptRolesInTransaction(ctx context.Context, conn *sql.Conn, source, target string) (PromptRole, PromptRole, error) {
	var roles [2]PromptRole
	ids := [2]string{source, target}
	for i, id := range ids {
		normal, err := wireuuid.Normalize(id)
		if err != nil {
			return roles[0], roles[1], errors.New("invalid Boss prompt session")
		}
		ids[i] = normal
	}
	raw, _, err := ReadSnapshotInTransaction(ctx, conn)
	if err != nil {
		return roles[0], roles[1], err
	}
	if len(raw) == 0 {
		return roles[0], roles[1], errors.New("Boss state is unavailable")
	}
	return decodePromptRoles(raw, ids)
}

// ReadManagedSettingsRole checks the same active roles Rust excludes from
// agent settings commands. An absent roster has no managed tasks.
func ReadManagedSettingsRole(ctx context.Context, db *sql.DB, task string) (bool, error) {
	role, err := ReadProjectSubmissionRole(ctx, db, task)
	return role.Managed(), err
}

// ReadProjectSubmissionRole resolves the current task against the durable roster.
func ReadProjectSubmissionRole(ctx context.Context, db *sql.DB, task string) (PromptRole, error) {
	id, err := wireuuid.Normalize(task)
	if err != nil {
		return PromptRole{}, err
	}
	raw, _, err := ReadSnapshot(ctx, db)
	if err != nil || len(raw) == 0 {
		return PromptRole{}, err
	}
	role, _, err := decodePromptRoles(raw, [2]string{id, id})
	return role, err
}

func decodePromptRoles(raw json.RawMessage, ids [2]string) (PromptRole, PromptRole, error) {
	var roles [2]PromptRole
	var state map[string]json.RawMessage
	if json.Unmarshal(raw, &state) != nil || state == nil {
		return roles[0], roles[1], errors.New("invalid Boss state")
	}
	parseID := func(raw json.RawMessage, optional bool) (string, error) {
		if len(raw) == 0 || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
			if optional {
				return "", nil
			}
			return "", errors.New("missing Boss session identity")
		}
		var id string
		if json.Unmarshal(raw, &id) != nil {
			return "", errors.New("invalid Boss session identity")
		}
		return wireuuid.Normalize(id)
	}
	apply := func(id string, set func(*PromptRole)) {
		if id == "" {
			return
		}
		for i := range ids {
			if ids[i] == id {
				set(&roles[i])
			}
		}
	}
	id, err := parseID(state["sessionId"], true)
	if err != nil {
		return roles[0], roles[1], err
	}
	apply(id, func(role *PromptRole) { role.Boss = true })
	if rawCounsel, exists := state["counsel"]; exists {
		var counsel map[string]json.RawMessage
		if json.Unmarshal(rawCounsel, &counsel) != nil || counsel == nil {
			return roles[0], roles[1], errors.New("invalid Counsel state")
		}
		id, err = parseID(counsel["sessionId"], true)
		if err != nil {
			return roles[0], roles[1], err
		}
		apply(id, func(role *PromptRole) { role.Counsel = true })
	}
	for _, group := range []struct {
		name     string
		required bool
		set      func(*PromptRole)
	}{
		{"employees", true, func(role *PromptRole) { role.Employee = true }},
		{"retiredEmployees", false, func(role *PromptRole) { role.RetiredEmployee = true }},
		{"planning", false, func(role *PromptRole) { role.Planning = true }},
	} {
		value, exists := state[group.name]
		if !exists && !group.required {
			continue
		}
		var records []map[string]json.RawMessage
		if !exists || json.Unmarshal(value, &records) != nil || records == nil {
			return roles[0], roles[1], errors.New("invalid Boss roster")
		}
		for _, record := range records {
			id, err = parseID(record["sessionId"], false)
			if err != nil {
				return roles[0], roles[1], err
			}
			apply(id, group.set)
		}
	}
	return roles[0], roles[1], nil
}
