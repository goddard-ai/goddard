package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"
)

// UpdateQueuedBossModel applies a selection to an unstarted shell. The caller
// holds the task lifecycle and saves the ticket through the same transaction.
func (s *LiveSessions) UpdateQueuedBossModel(ctx context.Context, task, provider, model string, effort *string, commit func(context.Context, *sql.Conn) error) error {
	snapshot, columns, err := s.BeginSessionUpdate(ctx, task)
	if err != nil {
		return err
	}
	if commit == nil || !columns.BossManaged || columns.ArchivedAt != nil || columns.MetadataRevision >= math.MaxInt64 || columns.Status != "idle" || metadataPresent(snapshot, "provider_cursor") {
		return errors.New("employee model requires an unstarted task shell")
	}
	var turns []json.RawMessage
	if json.Unmarshal(snapshot["turns"], &turns) != nil || len(turns) != 0 {
		return errors.New("employee provider has already started")
	}
	if err = ValidateStableProviderMode(provider, metadataString(snapshot, "runtime_mode")); err != nil {
		return err
	}
	candidate := cloneSession(snapshot)
	if columns.Provider != provider || columns.Model == nil || *columns.Model != model {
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
