//go:build darwin || linux

package boss

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"slices"
)

// Delegation is resolved from one assignment snapshot. A Boss-authority
// employee can select other roles but cannot pass that authority on.
type Delegation struct {
	unrestricted bool
	ceiling      employeeGrants
	files        fileGrant
}

func EmployeeDelegation(ctx context.Context, raw json.RawMessage, caller, persona string, authority bool) (*Delegation, error) {
	if authority {
		return nil, errors.New("only the boss or a human can grant an employee Boss authority")
	}
	if ctx.Value(employeeAssignmentKey{}) == nil {
		return nil, errors.New("employee summon requires scoped runtime ingress")
	}
	state, err := continuityObject(raw)
	if err != nil {
		return nil, err
	}
	parent, err := lookupAssignmentEmployee(state, caller, false)
	if err != nil {
		return nil, err
	}
	if parent == nil {
		return nil, errors.New("only the boss or a permitted employee can summon employees")
	}
	if err = verifyEmployeeGrant(ctx, parent); err != nil {
		return nil, err
	}
	if string(parent["workGoal"]) == `"assistant"` {
		return nil, errors.New("an Assistant cannot summon employees")
	}
	elevated, err := bossBoolDefault(parent, "bossAuthority")
	if err != nil {
		return nil, err
	}
	d := &Delegation{unrestricted: elevated}
	if elevated {
		return d, nil
	}
	if err = json.Unmarshal(parent["permissions"], &d.ceiling); err != nil {
		return nil, err
	}
	if !d.ceiling.Summon {
		return nil, errors.New("this persona cannot summon employees")
	}
	assigned, err := continuityUUID(parent, "personaId")
	if err != nil {
		return nil, err
	}
	if assigned != persona {
		return nil, errors.New("employees inherit their supervisor's boss-assigned persona")
	}
	d.files, err = employeeFileGrant(state, caller)
	return d, err
}

func (d *Delegation) Restrict(permissions json.RawMessage, pins []string) (json.RawMessage, []string, error) {
	if d.unrestricted {
		return permissions, pins, nil
	}
	var grants employeeGrants
	if err := json.Unmarshal(permissions, &grants); err != nil {
		return nil, nil, err
	}
	grants.clamp(d.ceiling)
	allowed := make([]string, 0, len(pins))
	for _, pin := range pins {
		name, err := bossFilePath(pin, false)
		if err == nil && d.files.allows(name, false) {
			allowed = append(allowed, name)
		}
	}
	raw, err := json.Marshal(grants)
	return raw, allowed, err
}

// Verify the final queued record before writing its session. The supervisor
// and assignment must still be active when the child is made durable.
func (l *PromptAuthorityLease) AuthorizeSummon(ctx context.Context, conn *sql.Conn, raw, record json.RawMessage, caller string) error {
	if ctx.Value(employeeAssignmentKey{}) == nil {
		return l.EnsureCoordinatorInTransaction(ctx, conn, caller)
	}
	var child struct {
		SupervisorID, PersonaID, WorkGoal string
		Permissions                       json.RawMessage
		BossAuthority                     bool
		PinnedFiles                       []string
	}
	if err := json.Unmarshal(record, &child); err != nil {
		return err
	}
	if child.SupervisorID != caller || child.WorkGoal != "actor" {
		return errors.New("invalid delegated assignment")
	}
	d, err := EmployeeDelegation(ctx, raw, caller, child.PersonaID, child.BossAuthority)
	if err != nil {
		return err
	}
	allowed, pins, err := d.Restrict(child.Permissions, child.PinnedFiles)
	if err != nil {
		return err
	}
	var actual, expected employeeGrants
	if json.Unmarshal(child.Permissions, &actual) != nil || json.Unmarshal(allowed, &expected) != nil || actual.Summon != expected.Summon || actual.Computer != expected.Computer || !slices.Equal(actual.Buckets, expected.Buckets) || !slices.Equal(actual.Integrations, expected.Integrations) || !slices.Equal(pins, child.PinnedFiles) {
		return errors.New("delegated assignment exceeds supervisor permissions")
	}
	var active bool
	if err = conn.QueryRowContext(ctx, "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=? AND archived_at IS NULL AND boss_managed=1)", caller).Scan(&active); err != nil {
		return err
	}
	if !active {
		return errors.New("employee supervisor is unavailable")
	}
	return nil
}
