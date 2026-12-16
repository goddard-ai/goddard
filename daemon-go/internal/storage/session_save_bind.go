package storage

import (
	"context"
	"errors"
	"reflect"
)

// sessionSaveStoredBase is a detached detail and the SQLite snapshot from
// which it was read. Both are needed when a cold tail or merge uses detail.
type sessionSaveStoredBase struct {
	session  sessionFields
	baseline *SessionWriteBaseline
}

func (s *LiveSessions) readSessionSaveStoredBase(ctx context.Context, cold sessionFields) (*sessionSaveStoredBase, error) {
	if s.db == nil || sessionDetailLoaded(cold) {
		return nil, errors.New("cold stored session is required")
	}
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	defer conn.Close()
	hydrated, _, baseline, err := loadSessionForUpdate(ctx, conn, cold)
	if err != nil {
		return nil, err
	}
	return &sessionSaveStoredBase{session: hydrated, baseline: baseline}, nil
}

// bindSessionSaveChanges admits planned rows to the live write coordinator.
// A cold row must use the exact stored baseline supplied to its planner,
// including when it stays cold after a rejected tail. Full-detail rows stay
// cold until commit; the transaction fences the live snapshot and database
// baseline again. The caller still coordinates other owners.
func (s *LiveSessions) bindSessionSaveChanges(ctx context.Context, plan *sessionSavePlan) ([]LiveSessionChange, error) {
	if plan == nil {
		return nil, errors.New("session save plan is required")
	}
	bound := make([]LiveSessionChange, 0, len(plan.changes))
	for _, change := range plan.changes {
		id, err := sessionID(change.Expected)
		if err != nil {
			return nil, err
		}
		expected := change.Expected
		if !sessionDetailLoaded(expected) {
			base, exists := plan.storedBases[id]
			if !exists && sessionDetailLoaded(change.Candidate) {
				return nil, errors.New("cold session save baseline is required")
			}
			if exists && base.baseline == nil {
				return nil, errors.New("invalid cold session save baseline")
			}
			snapshot, _, err := s.BeginColdSessionUpdate(ctx, id)
			if err != nil {
				return nil, err
			}
			if !reflect.DeepEqual(snapshot, expected) {
				return nil, ErrSessionWriteConflict
			}
			s.mu.Lock()
			track := s.updates[id]
			matched := track != nil && track.cold && track.baseline != nil && (!exists || *track.baseline == *base.baseline) && reflect.DeepEqual(s.sessions[id], expected)
			s.mu.Unlock()
			if !matched {
				return nil, ErrSessionWriteConflict
			}
			if exists {
				baseID, err := sessionID(base.session)
				if err != nil || baseID != id || !sessionDetailLoaded(base.session) {
					return nil, errors.New("invalid cold session save detail")
				}
			}
		} else {
			snapshot, _, err := s.BeginSessionUpdate(ctx, id)
			if err != nil {
				return nil, err
			}
			if !reflect.DeepEqual(snapshot, expected) {
				return nil, ErrSessionWriteConflict
			}
		}
		bound = append(bound, LiveSessionChange{Expected: cloneSession(expected), Candidate: cloneSession(change.Candidate), Columns: cloneColumns(change.Columns), fromCold: !sessionDetailLoaded(expected) && sessionDetailLoaded(change.Candidate)})
	}
	return bound, nil
}
