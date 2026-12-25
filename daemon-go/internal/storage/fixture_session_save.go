package storage

import (
	"context"
	"encoding/json"
	"errors"
)

// FixtureTaskStateSave exposes the incomplete coordinator only to the marked
// non-shipping fixture. Production must supply all runtime and Boss owners.
type FixtureTaskStateSave struct{ plan *preparedTaskStateSave }

func (s *LiveSessions) PrepareFixtureTaskStateSave(ctx context.Context, input *SessionSaveInput, taskViews bool, active map[string]string, store *ProjectlessStore, blobs *BlobStore, now uint64) (*FixtureTaskStateSave, error) {
	return s.prepareDesktopTaskStateSave(ctx, input, taskViews, active, store, blobs, now, false)
}

// PrepareDesktopTaskStateSave admits ordinary desktop writes alongside an
// existing Boss roster. Managed task and project writes still require their
// Boss lifecycle owner.
func (s *LiveSessions) PrepareDesktopTaskStateSave(ctx context.Context, input *SessionSaveInput, taskViews bool, active map[string]string, store *ProjectlessStore, blobs *BlobStore, now uint64) (*FixtureTaskStateSave, error) {
	return s.prepareDesktopTaskStateSave(ctx, input, taskViews, active, store, blobs, now, true)
}

func (s *LiveSessions) prepareDesktopTaskStateSave(ctx context.Context, input *SessionSaveInput, taskViews bool, active map[string]string, store *ProjectlessStore, blobs *BlobStore, now uint64, allowBossResidents bool) (*FixtureTaskStateSave, error) {
	if input == nil || s.db == nil {
		return nil, errors.New("fixture save is unavailable")
	}
	rows, err := s.db.QueryContext(ctx, `SELECT session_id FROM stable_runtime_links`)
	if err != nil {
		return nil, err
	}
	stable := make(map[string]struct{})
	for rows.Next() {
		var id string
		if err := rows.Scan(&id); err != nil {
			rows.Close()
			return nil, err
		}
		stable[id] = struct{}{}
	}
	if err := rows.Err(); err != nil {
		rows.Close()
		return nil, err
	}
	if err := rows.Close(); err != nil {
		return nil, err
	}
	_, residents := s.MetadataSnapshot()
	managedSessions := make(map[string]bool)
	managedProjects := make(map[string]bool)
	for _, row := range residents {
		if !metadataBool(row, "boss_managed") {
			continue
		}
		if !allowBossResidents {
			return nil, errors.New("fixture save does not support Boss-managed tasks")
		}
		id, err := sessionID(row)
		if err != nil {
			return nil, err
		}
		managedSessions[id] = true
		managedProjects[metadataString(row, "project_id")] = true
	}
	for _, project := range input.Projects {
		if managedProjects[project.ID] {
			return nil, errors.New("Boss-managed project requires its lifecycle owner")
		}
	}
	contexts := make(map[string]sessionSaveContext, len(input.Sessions))
	for _, row := range input.Sessions {
		id, err := sessionID(row)
		if err != nil {
			return nil, err
		}
		if managedSessions[id] || metadataBool(row, "boss_managed") {
			return nil, errors.New("Boss-managed task requires its lifecycle owner")
		}
		context := sessionSaveContext{taskViews: taskViews}
		_, context.stable = stable[id]
		if runtime, ok := active[id]; ok {
			value := runtime
			context.activeRuntime = &value
		}
		contexts[id] = context
	}
	plan, err := s.prepareTaskStateSave(ctx, input, contexts, store, now)
	if err != nil {
		return nil, err
	}
	for _, change := range plan.cascade.changes {
		if metadataBool(change.Expected, "boss_managed") || metadataBool(change.Candidate, "boss_managed") {
			return nil, errors.New("Boss-managed task requires its lifecycle owner")
		}
	}
	for _, id := range plan.cascade.ids {
		if managedSessions[id] {
			return nil, errors.New("task save would remove a Boss-managed task")
		}
	}
	plan.stableIDs = stable
	if err := externalizePreparedTaskStateSave(plan, blobs); err != nil {
		return nil, err
	}
	return &FixtureTaskStateSave{plan: plan}, nil
}

func (p *FixtureTaskStateSave) CascadeIDs() []string {
	if p == nil || p.plan == nil {
		return nil
	}
	return append([]string(nil), p.plan.cascade.ids...)
}

func (s *LiveSessions) CommitFixtureTaskStateSave(ctx context.Context, plan *FixtureTaskStateSave) ([]map[string]json.RawMessage, error) {
	if plan == nil {
		return nil, errors.New("fixture save plan is required")
	}
	return s.commitTaskStateSave(ctx, plan.plan)
}
