package boss

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"os"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// PromptRotationJournal contains the identities needed to recognize a Boss
// rotation alias. It does not implement rotation recovery or authorization.
// Its owner must serialize reads with every journal and Boss-pointer mutation.
type PromptRotationJournal struct {
	pendingOld, pendingNew string
	retired                map[string]struct{}
	lineage                map[string]bool
	coordinatorCheckSafe   bool
}

// LoadPromptRotationJournal reads the Rust rotation journal. A missing file is
// an empty journal. The returned value must be held under the daemon's Boss
// operation gate until the dependent admission commits.
func LoadPromptRotationJournal(path string) (*PromptRotationJournal, error) {
	data, err := os.ReadFile(path)
	if errors.Is(err, os.ErrNotExist) {
		return &PromptRotationJournal{retired: map[string]struct{}{}, coordinatorCheckSafe: true}, nil
	}
	if err != nil {
		return nil, err
	}
	return parsePromptRotationJournal(data)
}

func parsePromptRotationJournal(data []byte) (*PromptRotationJournal, error) {
	object, err := continuityObject(data)
	if err != nil {
		return nil, errors.New("invalid Boss rotation journal")
	}
	if err = validateRotationJournal(object); err != nil {
		return nil, err
	}
	parseIntent := func(raw json.RawMessage) (string, string, error) {
		fields, err := continuityObject(raw)
		if err != nil {
			return "", "", err
		}
		var bossID, oldID, newID *string
		var oldGeneration, createdAt *uint64
		if json.Unmarshal(fields["bossId"], &bossID) != nil || json.Unmarshal(fields["oldSessionId"], &oldID) != nil || json.Unmarshal(fields["newSessionId"], &newID) != nil || json.Unmarshal(fields["oldGeneration"], &oldGeneration) != nil || json.Unmarshal(fields["createdAt"], &createdAt) != nil || bossID == nil || oldID == nil || newID == nil || oldGeneration == nil || createdAt == nil {
			return "", "", errors.New("invalid Boss rotation intent")
		}
		if _, err := wireuuid.Normalize(*bossID); err != nil {
			return "", "", err
		}
		old, err := wireuuid.Normalize(*oldID)
		if err != nil {
			return "", "", err
		}
		next, err := wireuuid.Normalize(*newID)
		return old, next, err
	}
	journal := &PromptRotationJournal{retired: map[string]struct{}{}, lineage: map[string]bool{}, coordinatorCheckSafe: true}
	active, err := optionalPlanUUID(object, "activeSessionId")
	if err != nil {
		return nil, err
	}
	if active != "" {
		journal.lineage[active] = true
	}
	if raw := bytes.TrimSpace(object["intent"]); len(raw) > 0 && !bytes.Equal(raw, []byte("null")) {
		var err error
		journal.pendingOld, journal.pendingNew, err = parseIntent(raw)
		if err != nil {
			return nil, err
		}
		journal.lineage[journal.pendingOld] = true
		journal.lineage[journal.pendingNew] = true
	}
	if raw, exists := object["rotations"]; exists {
		var rotations []json.RawMessage
		if json.Unmarshal(raw, &rotations) != nil || rotations == nil {
			return nil, errors.New("invalid Boss rotations")
		}
		for _, item := range rotations {
			old, next, err := parseIntent(item)
			if err != nil {
				return nil, err
			}
			journal.retired[old] = struct{}{}
			journal.lineage[old] = true
			journal.lineage[next] = true
		}
	}
	return journal, nil
}

// ResolvePromptTargetInTransaction mirrors Boss alias selection for the given
// rotation snapshot and persisted task metadata. It is not an admission check.
// The caller holds both the Boss operation gate and the SQLite write reservation
// until admission commits; the journal must have been loaded under that gate.
func ResolvePromptTargetInTransaction(ctx context.Context, conn *sql.Conn, journal *PromptRotationJournal, target string) (string, error) {
	if conn == nil || journal == nil {
		return "", errors.New("Boss rotation authority is unavailable")
	}
	target, err := wireuuid.Normalize(target)
	if err != nil {
		return "", err
	}
	role, _, err := ReadPromptRolesInTransaction(ctx, conn, target, target)
	if err != nil {
		return "", err
	}
	fenced, err := promptBossChatFenced(ctx, conn, journal, target, role)
	if err != nil {
		return "", err
	}
	if !fenced {
		return target, nil
	}
	raw, _, err := ReadSnapshotInTransaction(ctx, conn)
	if err != nil || len(raw) == 0 {
		return "", errors.New("Boss state is unavailable")
	}
	var state struct {
		SessionID *string `json:"sessionId"`
	}
	if json.Unmarshal(raw, &state) != nil {
		return "", errors.New("invalid Boss state")
	}
	if state.SessionID == nil {
		return target, nil
	}
	return wireuuid.Normalize(*state.SessionID)
}

// promptBossChatFenced detects retired and staged Boss credentials even when
// there is no active pointer to which a target could be aliased.
func promptBossChatFenced(ctx context.Context, conn *sql.Conn, journal *PromptRotationJournal, target string, role PromptRole) (bool, error) {
	if conn == nil || journal == nil {
		return false, errors.New("Boss rotation authority is unavailable")
	}
	if role.Boss || role.Counsel {
		return false, nil
	}
	_, retired := journal.retired[target]
	fenced := retired || journal.pendingOld == target || journal.pendingNew == target
	if fenced {
		return true, nil
	}
	raw, _, err := ReadSnapshotInTransaction(ctx, conn)
	if err != nil || len(raw) == 0 {
		return false, errors.New("Boss state is unavailable")
	}
	var state struct {
		Identity struct {
			ID *string `json:"id"`
		} `json:"identity"`
	}
	if json.Unmarshal(raw, &state) != nil || state.Identity.ID == nil {
		return false, errors.New("Boss identity is unavailable")
	}
	bossID, err := wireuuid.Normalize(*state.Identity.ID)
	if err != nil {
		return false, err
	}
	if !role.EmployeeIncludingRetired() && !role.Planning {
		var project string
		var managed bool
		var archived sql.NullInt64
		err = conn.QueryRowContext(ctx, `SELECT project_id,boss_managed,archived_at FROM sessions WHERE id=?`, target).Scan(&project, &managed, &archived)
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return false, err
		}
		if err == nil {
			project, err = wireuuid.Normalize(project)
			if err != nil {
				return false, err
			}
			fenced = managed && archived.Valid && project == bossID
		}
	}
	return fenced, nil
}
