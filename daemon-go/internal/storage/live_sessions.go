package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"sync"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type sessionFields = map[string]json.RawMessage

// LiveSessions coordinates experimental in-memory session hydration. It does
// not yet provide the complete daemon catalog, persistence, or Boss behavior.
type LiveSessions struct {
	mu                sync.Mutex
	writeMu           sync.Mutex
	removalInProgress bool
	removed           map[string]struct{}
	removedProjects   map[string]struct{}
	db                *sql.DB
	updates           map[string]*liveUpdate
	sessions          map[string]sessionFields
	order             []string
	projects          []Project
	read              func(context.Context, sessionFields) (sessionFields, error)
}

// NewLiveSessions uses a fresh database connection for each hydration, keeping
// SQLite reads outside the session lock and off the store's write connection.
func NewLiveSessions(db *sql.DB) *LiveSessions {
	return &LiveSessions{db: db, updates: make(map[string]*liveUpdate), sessions: make(map[string]sessionFields), removed: make(map[string]struct{}), removedProjects: make(map[string]struct{}), read: func(ctx context.Context, skeleton sessionFields) (sessionFields, error) {
		if db == nil {
			return nil, errors.New("session database is unavailable")
		}
		conn, err := db.Conn(ctx)
		if err != nil {
			return nil, err
		}
		defer conn.Close()
		return HydrateStoredSession(ctx, conn, skeleton)
	}}
}

func cloneSession(session sessionFields) sessionFields {
	if session == nil {
		return nil
	}
	copy := make(sessionFields, len(session))
	for key, value := range session {
		copy[key] = append(json.RawMessage(nil), value...)
	}
	return copy
}

func sessionID(session sessionFields) (string, error) {
	var id string
	if json.Unmarshal(session["id"], &id) != nil {
		return "", errors.New("invalid session ID")
	}
	return wireuuid.Normalize(id)
}

// Put replaces a session using a private copy, so callers cannot mutate state
// without going through this coordinator. Inputs must already be validated.
func (s *LiveSessions) Put(session map[string]json.RawMessage) error {
	id, err := sessionID(session)
	if err != nil {
		return err
	}
	copy := cloneSession(session)
	copy["id"], _ = json.Marshal(id)
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, removed := s.removed[id]; removed {
		return ErrSessionRemoved
	}
	if _, removed := s.removedProjects[jsonString(copy["project_id"])]; removed {
		return ErrSessionWriteConflict
	}
	if update := s.updates[id]; update != nil && update.dirty {
		return ErrSessionWriteConflict
	}
	if _, exists := s.sessions[id]; !exists {
		s.order = append(s.order, id)
	}
	s.sessions[id] = copy
	delete(s.updates, id)
	return nil
}

func (s *LiveSessions) Remove(id string) error {
	id, err := wireuuid.Normalize(id)
	if err != nil {
		return err
	}
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	s.mu.Lock()
	defer s.mu.Unlock()
	if update := s.updates[id]; update != nil && update.dirty {
		return ErrSessionWriteConflict
	}
	if _, exists := s.sessions[id]; exists {
		delete(s.sessions, id)
		delete(s.updates, id)
		for i, current := range s.order {
			if current == id {
				s.order = append(s.order[:i], s.order[i+1:]...)
				break
			}
		}
	}
	return nil
}

// HasSession checks membership without cloning the transcript.
func (s *LiveSessions) HasSession(id string) bool {
	id, err := wireuuid.Normalize(id)
	if err != nil {
		return false
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.sessions[id] != nil
}

// SideChatParent reads the list column without copying transcript contents.
func (s *LiveSessions) SideChatParent(id string) string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return metadataString(s.sessions[id], "side_chat_of")
}

// Get returns a detached snapshot, or nil if the session is absent.
func (s *LiveSessions) Get(id string) (map[string]json.RawMessage, error) {
	id, err := wireuuid.Normalize(id)
	if err != nil {
		return nil, err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	return cloneSession(s.sessions[id]), nil
}

func sessionDetailLoaded(session sessionFields) bool {
	if raw, exists := session["detail_loaded"]; exists {
		var loaded bool
		return json.Unmarshal(raw, &loaded) == nil && loaded
	}
	return true // serde's default for older or already hydrated sessions
}

// Hydrate reads a skeleton outside the lock, then merges only if the live
// session is still a skeleton. A concurrently hydrated session wins; a
// removed session is returned to the caller but is not reinserted.
func (s *LiveSessions) Hydrate(ctx context.Context, id string) (map[string]json.RawMessage, error) {
	id, err := wireuuid.Normalize(id)
	if err != nil {
		return nil, err
	}
	s.mu.Lock()
	snapshot := cloneSession(s.sessions[id])
	s.mu.Unlock()
	if snapshot == nil {
		return nil, nil
	}
	if !sessionDetailLoaded(snapshot) {
		snapshot, err = s.read(ctx, snapshot)
		if err != nil {
			return nil, err
		}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	current := s.sessions[id]
	if current == nil {
		return cloneSession(snapshot), nil
	}
	if !sessionDetailLoaded(current) && sessionDetailLoaded(snapshot) {
		if track := s.updates[id]; track != nil && track.reserved {
			return nil, ErrSessionWriteConflict
		}
		var messages []map[string]any
		decoder := json.NewDecoder(bytes.NewReader(snapshot["messages"]))
		decoder.UseNumber()
		if err := decoder.Decode(&messages); err != nil {
			return nil, err
		}
		current, err = mergeSessionDetail(current, snapshot, messages)
		if err != nil {
			return nil, err
		}
		s.sessions[id] = current
	}
	return cloneSession(current), nil
}
