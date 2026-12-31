package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"
)

// UpdateBossModel applies a selection to an unstarted or retired runtime. The caller
// holds the task lifecycle and saves the ticket through the same transaction.
func (s *LiveSessions) UpdateBossModel(ctx context.Context, task, provider, model string, effort *string, restart bool, commit func(context.Context, *sql.Conn) error) error {
	snapshot, columns, err := s.BeginSessionUpdate(ctx, task)
	if err != nil {
		return err
	}
	if commit == nil || !columns.BossManaged || columns.MetadataRevision >= math.MaxInt64 {
		return errors.New("employee session is unavailable")
	}
	if restart {
		if columns.Provider != provider {
			return errors.New("changing providers requires a provider handoff")
		}
		if !oneOf(columns.Status, "idle", "failed") {
			return errors.New("employee runtime is still active")
		}
	} else if columns.Status != "idle" || columns.ArchivedAt != nil || metadataPresent(snapshot, "provider_cursor") {
		return errors.New("employee model requires an idle task shell")
	}
	var turns []json.RawMessage
	if json.Unmarshal(snapshot["turns"], &turns) != nil || !restart && len(turns) != 0 {
		return errors.New("employee provider has already started")
	}
	if err = ValidateStableProviderMode(provider, metadataString(snapshot, "runtime_mode")); err != nil {
		return err
	}
	candidate := cloneSession(snapshot)
	if restart || columns.Provider != provider || columns.Model == nil || *columns.Model != model {
		delete(candidate, "context_window")
		delete(candidate, "service_tier")
	}
	delete(candidate, "route_decision")
	candidate["auto_route"] = json.RawMessage("false")
	candidate["provider"], _ = json.Marshal(provider)
	candidate["model"], _ = json.Marshal(model)
	delete(candidate, "reasoning_effort")
	if effort != nil {
		candidate["reasoning_effort"], _ = json.Marshal(*effort)
	}
	candidate["metadata_revision"], _ = json.Marshal(columns.MetadataRevision + 1)
	updated, err := TaskMetadataColumns(columns, candidate)
	if err != nil {
		return err
	}
	return s.applySessionChanges(ctx, []LiveSessionChange{{Expected: snapshot, Candidate: candidate, Columns: updated}}, nil, commit)
}
