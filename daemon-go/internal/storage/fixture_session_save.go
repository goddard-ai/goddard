package storage

import (
	"context"
	"encoding/json"
	"errors"
)

// FixtureTaskStateSave exposes the incomplete coordinator only to the marked
// non-shipping fixture. Production must supply all runtime and Boss owners.
type FixtureTaskStateSave struct{ plan *preparedTaskStateSave }

func (s *LiveSessions) PrepareFixtureTaskStateSave(ctx context.Context, input *SessionSaveInput, taskViews bool, store *ProjectlessStore, blobs *BlobStore, now uint64) (*FixtureTaskStateSave, error) {
	if input == nil || s.db == nil {
		return nil, errors.New("fixture save is unavailable")
	}
	var links int
	if err := s.db.QueryRowContext(ctx, `SELECT count(*) FROM stable_runtime_links`).Scan(&links); err != nil {
		return nil, err
	}
	if links != 0 {
		return nil, errors.New("fixture save does not support stable runtime links")
	}
	_, residents := s.MetadataSnapshot()
	for _, row := range append(residents, input.Sessions...) {
		if metadataBool(row, "boss_managed") {
			return nil, errors.New("fixture save does not support Boss-managed tasks")
		}
	}
	contexts := make(map[string]sessionSaveContext, len(input.Sessions))
	for _, row := range input.Sessions {
		id, err := sessionID(row)
		if err != nil {
			return nil, err
		}
		contexts[id] = sessionSaveContext{taskViews: taskViews}
	}
	plan, err := s.prepareTaskStateSave(ctx, input, contexts, store, now)
	if err != nil {
		return nil, err
	}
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
