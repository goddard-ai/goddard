package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"
	"time"
)

// SaveBossDispatchWorktree attaches a newly created worktree to the exact
// employee shell used during preparation. The daemon retains both lifecycle
// and Boss authority until the transaction completes.
func (s *LiveSessions) SaveBossDispatchWorktree(ctx context.Context, expected map[string]json.RawMessage, columns SessionColumns, path, name string, base *string, authorize func(context.Context, *sql.Conn) error) error {
	if authorize == nil || path == "" || name == "" || !columns.BossManaged || columns.ArchivedAt != nil || metadataBool(expected, "incognito") {
		return errors.New("Boss worktree write requires an active persistent employee")
	}
	if raw := expected["workspace"]; saveNonNull(raw) {
		current, ok := decodeWorkspace(raw)
		if !ok || (current["kind"] != "local" && current["kind"] != "newWorktree") {
			return errors.New("Boss task already has a workspace")
		}
	}
	workspace := map[string]any{"kind": "worktree", "path": path, "name": name}
	if base != nil {
		workspace["baseBranch"] = *base
	}
	raw, err := json.Marshal(workspace)
	if err != nil {
		return err
	}
	saved := string(raw)
	columns.Workspace = &saved
	candidate := cloneSession(expected)
	candidate["workspace"] = raw
	return s.applySessionChanges(ctx, []LiveSessionChange{{Expected: expected, Candidate: candidate, Columns: columns}}, nil, func(ctx context.Context, conn *sql.Conn) error {
		return validateBossRuntimeWrite(ctx, conn, authorize)
	})
}

// AdoptBossDispatchWorktree atomically records the former owner's forwarding
// edge and the recipient's workspace. The caller holds both lifecycle gates,
// verifies that the paths refer to the admitted Git checkout, and supplies a
// transaction validator for the Boss ticket, former owner and retry lineage.
func (s *LiveSessions) AdoptBossDispatchWorktree(
	ctx context.Context, owner, recipient string,
	authorize func(context.Context, *sql.Conn) error,
) error {
	if authorize == nil || owner == recipient {
		return errors.New("Boss worktree adoption authority is unavailable")
	}
	from, fromColumns, err := s.BeginSessionUpdate(ctx, owner)
	if err != nil {
		return err
	}
	to, toColumns, err := s.BeginSessionUpdate(ctx, recipient)
	if err != nil {
		return err
	}
	if fromColumns.ID == toColumns.ID || fromColumns.ProjectID != toColumns.ProjectID ||
		!fromColumns.BossManaged || !toColumns.BossManaged || toColumns.ArchivedAt != nil ||
		metadataBool(from, "incognito") || metadataBool(to, "incognito") {
		return errors.New("Boss worktree adoption requires two persistent employees on the same project")
	}
	source, ok := decodeWorkspace(from["workspace"])
	if !ok || source["kind"] != "worktree" {
		return errors.New("Boss adoption source does not own a worktree")
	}
	if adopter, exists := source["adoptedBy"]; exists && adopter != toColumns.ID {
		return errors.New("Boss worktree was already adopted by another employee")
	}
	delete(source, "adoptedBy")
	sourceWorkspace, err := json.Marshal(source)
	if err != nil {
		return err
	}
	if raw := to["workspace"]; saveNonNull(raw) {
		current, ok := decodeWorkspace(raw)
		if !ok {
			return errors.New("Boss adoption recipient has an invalid workspace")
		}
		encoded, err := json.Marshal(current)
		if err != nil {
			return err
		}
		if current["kind"] != "local" && current["kind"] != "newWorktree" &&
			(current["kind"] != "worktree" || string(encoded) != string(sourceWorkspace) || !bossWorkspaceForwardedTo(from["workspace"], toColumns.ID)) {
			return errors.New("Boss adoption recipient already owns a different workspace")
		}
	}
	source["adoptedBy"] = toColumns.ID
	forwardedWorkspace, err := json.Marshal(source)
	if err != nil {
		return err
	}
	fromCandidate, toCandidate := cloneSession(from), cloneSession(to)
	fromCandidate["workspace"], toCandidate["workspace"] = forwardedWorkspace, sourceWorkspace
	fromValue, toValue := string(forwardedWorkspace), string(sourceWorkspace)
	fromColumns.Workspace, toColumns.Workspace = &fromValue, &toValue
	changes := []LiveSessionChange{
		{Expected: from, Candidate: fromCandidate, Columns: fromColumns},
		{Expected: to, Candidate: toCandidate, Columns: toColumns},
	}
	return s.applySessionChanges(ctx, changes, nil, func(ctx context.Context, conn *sql.Conn) error {
		link, err := LoadStableLink(ctx, conn, fromColumns.ID)
		if err != nil {
			return err
		}
		if link != nil {
			return errors.New("Boss adoption source still has a runtime attachment")
		}
		return validateBossRuntimeWrite(ctx, conn, authorize)
	})
}

func bossWorkspaceForwardedTo(raw json.RawMessage, recipient string) bool {
	workspace, ok := decodeWorkspace(raw)
	return ok && workspace["adoptedBy"] == recipient
}

// MoveBossWorkspace changes only the session's checkout pointer. Neither
// checkout is reset or removed. The admission ticket commits with the move.
func (s *LiveSessions) MoveBossWorkspace(ctx context.Context, task, project, from string, workspace json.RawMessage, commit func(context.Context, *sql.Conn) error) error {
	snapshot, columns, err := s.BeginSessionUpdate(ctx, task)
	if err != nil {
		return err
	}
	if commit == nil || !columns.BossManaged || columns.ArchivedAt != nil || !oneOf(columns.Status, "idle", "failed") || metadataBool(snapshot, "incognito") || columns.MetadataRevision >= math.MaxInt64 {
		return errors.New("employee workspace cannot be changed")
	}
	current := project
	if metadataPresent(snapshot, "workspace") {
		saved, ok := decodeWorkspace(snapshot["workspace"])
		if !ok || saved["adoptedBy"] != nil || saved["kind"] != "local" && saved["kind"] != "worktree" {
			return errors.New("employee workspace unavailable")
		}
		if saved["kind"] == "worktree" {
			current, _ = saved["path"].(string)
		}
	}
	if current != from {
		return errors.New("employee checkout changed during retirement")
	}
	candidate := cloneSession(snapshot)
	candidate["workspace"] = workspace
	candidate["metadata_revision"], _ = json.Marshal(columns.MetadataRevision + 1)
	candidate["updated_at"], _ = json.Marshal(max(columns.UpdatedAt, uint64(time.Now().Unix())))
	updated, err := TaskMetadataColumns(columns, candidate)
	if err != nil {
		return err
	}
	return s.commitProviderSwitch(ctx, task, LiveSessionChange{Expected: snapshot, Candidate: candidate, Columns: updated}, commit)
}
