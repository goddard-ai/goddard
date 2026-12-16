package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"reflect"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// liveUpdate is anchored to the SQLite snapshot from which the live session
// was hydrated. version advances for each accepted in-memory edit.
type liveUpdate struct {
	baseline *SessionWriteBaseline
	columns  SessionColumns
	version  uint64
	dirty    bool
}

// BeginSessionUpdate hydrates and tracks an existing cold session with columns
// and a baseline read from the same SQLite snapshot. A session already changed
// in memory is never replaced by the stored copy. The host must own the data
// directory and coordinate other session writers with this coordinator.
func (s *LiveSessions) BeginSessionUpdate(ctx context.Context, sessionKey string) (map[string]json.RawMessage, SessionColumns, error) {
	id, err := wireuuid.Normalize(sessionKey)
	if err != nil {
		return nil, SessionColumns{}, err
	}
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	s.mu.Lock()
	if track := s.updates[id]; track != nil {
		snapshot, columns := cloneSession(s.sessions[id]), cloneColumns(track.columns)
		s.mu.Unlock()
		return snapshot, columns, nil
	}
	snapshot := cloneSession(s.sessions[id])
	s.mu.Unlock()
	if snapshot == nil {
		return nil, SessionColumns{}, sql.ErrNoRows
	}
	if s.db == nil {
		return nil, SessionColumns{}, errors.New("session database is unavailable")
	}
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return nil, SessionColumns{}, err
	}
	hydrated, columns, baseline, err := loadSessionForUpdate(ctx, conn, snapshot)
	_ = conn.Close()
	if err != nil {
		return nil, SessionColumns{}, err
	}
	if sessionDetailLoaded(snapshot) {
		if !reflect.DeepEqual(snapshot, hydrated) {
			return nil, SessionColumns{}, ErrSessionWriteConflict
		}
	} else {
		// A cold live row can itself contain unsaved metadata. Do not bind it
		// to older database columns and later overwrite those live edits.
		projection, err := ProjectSession(columns)
		if err != nil {
			return nil, SessionColumns{}, err
		}
		encoded, err := json.Marshal(projection)
		if err != nil {
			return nil, SessionColumns{}, err
		}
		var stored sessionFields
		if err = json.Unmarshal(encoded, &stored); err != nil {
			return nil, SessionColumns{}, err
		}
		if !reflect.DeepEqual(snapshot, stored) {
			return nil, SessionColumns{}, ErrSessionWriteConflict
		}
	}
	if _, err = PrepareExistingSessionWrite(columns, hydrated, baseline); err != nil {
		return nil, SessionColumns{}, err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if !reflect.DeepEqual(s.sessions[id], snapshot) || s.updates[id] != nil {
		return nil, SessionColumns{}, ErrSessionWriteConflict
	}
	s.sessions[id] = cloneSession(hydrated)
	s.updates[id] = &liveUpdate{baseline: baseline, columns: cloneColumns(columns)}
	return cloneSession(hydrated), cloneColumns(columns), nil
}

// TrackSessionForUpdate admits a hydrated session and its matching database
// baseline to the live coordinator. The host must obtain both from
// LoadSessionForUpdate and serialize admission with other state owners. It
// cannot replace a live session that changed since the supplied snapshot.
func (s *LiveSessions) TrackSessionForUpdate(snapshot map[string]json.RawMessage, columns SessionColumns, baseline *SessionWriteBaseline) error {
	id, err := sessionID(snapshot)
	if err != nil {
		return err
	}
	if !sessionDetailLoaded(snapshot) {
		return errors.New("cannot track unhydrated session")
	}
	if _, err = PrepareExistingSessionWrite(columns, snapshot, baseline); err != nil {
		return err
	}
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	s.mu.Lock()
	defer s.mu.Unlock()
	if !reflect.DeepEqual(s.sessions[id], snapshot) || s.updates[id] != nil {
		return ErrSessionWriteConflict
	}
	copyBase := *baseline
	s.updates[id] = &liveUpdate{baseline: &copyBase, columns: cloneColumns(columns)}
	return nil
}

// StageSessionUpdate replaces a tracked live snapshot if it has not changed
// since expected was read. The host supplies the corresponding validated
// columns and coordinates all other session and checkpoint mutations.
func (s *LiveSessions) StageSessionUpdate(expected, candidate map[string]json.RawMessage, columns SessionColumns) error {
	id, err := sessionID(expected)
	if err != nil {
		return err
	}
	candidateID, err := sessionID(candidate)
	if err != nil || candidateID != id {
		return errors.New("session identity mismatch")
	}
	s.mu.Lock()
	track := s.updates[id]
	if track == nil || !reflect.DeepEqual(s.sessions[id], expected) {
		s.mu.Unlock()
		return ErrSessionWriteConflict
	}
	admitted, baseline, version := track, *track.baseline, track.version
	s.mu.Unlock()
	if _, err = PrepareExistingSessionWrite(columns, candidate, &baseline); err != nil {
		return err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	track = s.updates[id]
	if track != admitted || track.version != version || track.baseline.digest != baseline.digest || !reflect.DeepEqual(s.sessions[id], expected) {
		return ErrSessionWriteConflict
	}
	s.sessions[id] = cloneSession(candidate)
	track.columns = cloneColumns(columns)
	track.version++
	track.dirty = true
	return nil
}

// FlushSession persists a tracked dirty snapshot and its transcript index.
// It serializes writes and removal outside the state lock. Edits made during
// the transaction remain dirty; a failed or conflicting write leaves the
// original dirty snapshot available for retry. This does not implement Rust's
// batch scheduler, new-session saves, or generation-changing rewinds.
func (s *LiveSessions) FlushSession(ctx context.Context, sessionKey string) error {
	id, err := wireuuid.Normalize(sessionKey)
	if err != nil {
		return err
	}
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	s.mu.Lock()
	track := s.updates[id]
	if track == nil || !track.dirty {
		s.mu.Unlock()
		return nil
	}
	snapshot, columns, baseline, version := cloneSession(s.sessions[id]), cloneColumns(track.columns), *track.baseline, track.version
	s.mu.Unlock()
	if s.db == nil {
		return errors.New("session database is unavailable")
	}
	prepared, err := PrepareExistingSessionWrite(columns, snapshot, &baseline)
	if err != nil {
		return err
	}
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	if err = prepared.Write(ctx, conn); err != nil {
		return err
	}
	next, err := sessionBaselineInTransaction(ctx, conn, id)
	if err != nil {
		return err
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		return err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	track = s.updates[id]
	// Put, Remove, and tracking admission are excluded by writeMu.
	track.baseline = next
	if track.version == version {
		s.sessions[id] = prepared.Session()
		track.dirty = false
	}
	return nil
}
