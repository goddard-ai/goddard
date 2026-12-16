package storage

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// SessionRemoval is an optimistic snapshot of a task and its descendant side
// chats. The lifecycle owner must fence runtimes and service cleanup before
// committing it. The transaction does not remove projectless projects.
type SessionRemoval struct {
	root      string
	snapshots []map[string]json.RawMessage
}

// IDs returns a detached ordered list, with the parent before its descendants.
func (p *SessionRemoval) IDs() []string {
	result := make([]string, 0, len(p.snapshots))
	for _, snapshot := range p.snapshots {
		id, _ := sessionID(snapshot)
		result = append(result, id)
	}
	return result
}

// sessionTreeLocked walks each live row once per level in catalog order. A
// visited set prevents malformed cyclic relationships from hanging removal.
func (s *LiveSessions) sessionTreeLocked(root string) []string {
	queue := []string{root}
	result := []string{}
	seen := map[string]bool{root: true}
	for i := 0; i < len(queue); i++ {
		if s.sessions[queue[i]] != nil {
			result = append(result, queue[i])
		}
		for _, id := range s.order {
			if seen[id] {
				continue
			}
			var parent string
			if json.Unmarshal(s.sessions[id]["side_chat_of"], &parent) != nil {
				continue
			}
			parent, err := wireuuid.Normalize(parent)
			if err == nil && parent == queue[i] {
				seen[id] = true
				queue = append(queue, id)
			}
		}
	}
	return result
}

// BeginSessionRemoval tracks each row without loading cold transcripts and
// captures its expected state. Membership is checked again at commit.
func (s *LiveSessions) BeginSessionRemoval(ctx context.Context, key string) (*SessionRemoval, error) {
	root, err := wireuuid.Normalize(key)
	if err != nil {
		return nil, err
	}
	s.mu.Lock()
	ids := s.sessionTreeLocked(root)
	s.mu.Unlock()
	plan := &SessionRemoval{root: root}
	for _, id := range ids {
		snapshot, err := s.Get(id)
		if err != nil {
			return nil, err
		}
		if snapshot == nil {
			return nil, ErrSessionWriteConflict
		}
		var tracked map[string]json.RawMessage
		if sessionDetailLoaded(snapshot) {
			tracked, _, err = s.BeginSessionUpdate(ctx, id)
		} else {
			tracked, _, err = s.BeginColdSessionUpdate(ctx, id)
		}
		if err != nil {
			return nil, err
		}
		plan.snapshots = append(plan.snapshots, tracked)
	}
	return plan, nil
}

// CommitSessionRemoval deletes all captured rows atomically and rejects stale
// snapshots or descendants added since preparation. It does not stop runtimes.
func (s *LiveSessions) CommitSessionRemoval(ctx context.Context, plan *SessionRemoval) error {
	if plan == nil {
		return errors.New("session removal plan is required")
	}
	if len(plan.snapshots) == 0 {
		s.writeMu.Lock()
		defer s.writeMu.Unlock()
		s.mu.Lock()
		defer s.mu.Unlock()
		if len(s.sessionTreeLocked(plan.root)) != 0 {
			return ErrSessionWriteConflict
		}
		return nil
	}
	return s.applySessionChangesWithTree(ctx, nil, plan.snapshots, nil, plan.root)
}
