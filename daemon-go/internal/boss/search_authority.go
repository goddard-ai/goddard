package boss

import (
	"context"
	"database/sql"
	"encoding/json"
)

// SearchAuthority is captured before a transcript scan and checked again
// before releasing results. Only scoped Counsel credentials bypass tool settings.
type SearchAuthority struct {
	AllProjects bool
	Counsel     bool
}

func ReadSearchAuthority(ctx context.Context, db *sql.DB, caller string) (SearchAuthority, error) {
	raw, _, err := ReadSnapshot(ctx, db)
	if err != nil || len(raw) == 0 {
		return SearchAuthority{}, err
	}
	return searchAuthority(raw, caller)
}

func searchAuthority(raw json.RawMessage, caller string) (SearchAuthority, error) {
	role, _, err := decodePromptRoles(raw, [2]string{caller, caller})
	if err != nil {
		return SearchAuthority{}, err
	}
	authority := SearchAuthority{AllProjects: role.BossPrincipal() || role.Counsel, Counsel: role.Counsel}
	if authority.AllProjects || !role.Employee {
		return authority, nil
	}
	state, err := continuityObject(raw)
	if err != nil {
		return SearchAuthority{}, err
	}
	employees, err := continuityArray(state, "employees")
	if err != nil {
		return SearchAuthority{}, err
	}
	for _, item := range employees {
		employee, err := continuityObject(item)
		if err != nil {
			return SearchAuthority{}, err
		}
		id, err := continuityUUID(employee, "sessionId")
		if err != nil {
			return SearchAuthority{}, err
		}
		if id != caller {
			continue
		}
		grant, err := bossBoolDefault(employee, "bossAuthority")
		if err != nil {
			return SearchAuthority{}, err
		}
		expired, err := bossEmployeeExpired(employee)
		if err != nil {
			return SearchAuthority{}, err
		}
		authority.AllProjects = grant && !expired
		break
	}
	return authority, nil
}
