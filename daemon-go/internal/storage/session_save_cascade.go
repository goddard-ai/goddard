package storage

import (
	"context"
	"encoding/json"
	"errors"
	"reflect"
	"sort"
)

// sessionSaveCascade separates existing rows to delete from newly admitted
// rows that must be tombstoned without ever being inserted.
type sessionSaveCascade struct {
	ids         []string
	roots       []string
	changes     []LiveSessionChange
	created     []*newSessionSave
	discarded   []*newSessionSave
	removals    []sessionFields
	candidates  map[string]sessionFields
	storedBases map[string]sessionSaveStoredBase
}

func planSessionSaveCascade(plan *sessionSavePlan) (*sessionSaveCascade, error) {
	if plan == nil {
		return nil, errors.New("session save plan is required")
	}
	removed := archivedDescendants(plan.sessions)
	out := &sessionSaveCascade{candidates: make(map[string]sessionFields), storedBases: plan.storedBases}
	for id := range removed {
		out.ids = append(out.ids, id)
	}
	sort.Strings(out.ids)
	for _, id := range out.ids {
		candidate := plan.sessions[id]
		if candidate == nil {
			return nil, errors.New("missing cascaded session")
		}
		var workspace struct{ Kind, Path string }
		if raw := candidate["workspace"]; len(raw) > 0 && json.Unmarshal(raw, &workspace) != nil {
			return nil, errors.New("invalid cascaded session workspace")
		}
		if workspace.Kind == "worktree" {
			out.roots = append(out.roots, workspace.Path)
		}
		if original := plan.residents[id]; original != nil {
			out.removals = append(out.removals, cloneSession(original))
			out.candidates[id] = cloneSession(candidate)
		}
	}
	for _, change := range plan.changes {
		id, err := sessionID(change.Expected)
		if err != nil {
			return nil, err
		}
		if !removed[id] {
			out.changes = append(out.changes, change)
		}
	}
	for _, created := range plan.created {
		if created == nil {
			return nil, errors.New("invalid new session")
		}
		if removed[created.columns.ID] {
			out.discarded = append(out.discarded, created)
		} else {
			out.created = append(out.created, created)
		}
	}
	if len(out.removals)+len(out.discarded) != len(out.ids) {
		return nil, errors.New("cascaded session has no original or admission")
	}
	return out, nil
}

// bindSessionSaveCascade tracks existing removal snapshots. A cold base used by
// planning must still match the tracked SQLite snapshot before deletion.
func (s *LiveSessions) bindSessionSaveCascade(ctx context.Context, cascade *sessionSaveCascade) ([]sessionFields, error) {
	if cascade == nil {
		return nil, errors.New("session save cascade is required")
	}
	bound := make([]sessionFields, 0, len(cascade.removals))
	for _, expected := range cascade.removals {
		id, err := sessionID(expected)
		if err != nil {
			return nil, err
		}
		var snapshot sessionFields
		if sessionDetailLoaded(expected) {
			snapshot, _, err = s.BeginSessionUpdate(ctx, id)
		} else {
			snapshot, _, err = s.BeginColdSessionUpdate(ctx, id)
		}
		if err != nil {
			return nil, err
		}
		if !reflect.DeepEqual(snapshot, expected) {
			return nil, ErrSessionWriteConflict
		}
		if base, exists := cascade.storedBases[id]; exists {
			s.mu.Lock()
			track := s.updates[id]
			matches := track != nil && track.baseline != nil && base.baseline != nil && *track.baseline == *base.baseline && reflect.DeepEqual(s.sessions[id], expected)
			s.mu.Unlock()
			if !matches {
				return nil, ErrSessionWriteConflict
			}
		}
		bound = append(bound, cloneSession(snapshot))
	}
	return bound, nil
}
