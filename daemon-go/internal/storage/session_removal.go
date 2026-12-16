package storage

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ErrSessionRemoved fences stale task snapshots for this daemon lifetime.
var ErrSessionRemoved = errors.New("session has been removed")

// SessionRemoval is an optimistic snapshot of a task and its descendant side
// chats. The lifecycle owner must fence runtimes and service cleanup before
// committing it. The transaction does not remove projectless projects.
type SessionRemoval struct {
	root      string
	snapshots []map[string]json.RawMessage
}

type projectlessRemoval struct {
	store   *ProjectlessStore
	project Project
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

// sessionTreeLocked indexes the current catalog once, preserving sibling order.
// A visited set prevents malformed cyclic relationships from hanging removal.
func (s *LiveSessions) sessionTreeLocked(root string) []string {
	children := make(map[string][]string)
	for _, id := range s.order {
		var parent string
		if json.Unmarshal(s.sessions[id]["side_chat_of"], &parent) != nil {
			continue
		}
		parent, err := wireuuid.Normalize(parent)
		if err == nil {
			children[parent] = append(children[parent], id)
		}
	}
	queue := []string{root}
	result := []string{}
	seen := map[string]bool{root: true}
	for i := 0; i < len(queue); i++ {
		if s.sessions[queue[i]] != nil {
			result = append(result, queue[i])
		}
		for _, id := range children[queue[i]] {
			if !seen[id] {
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
		s.removed[plan.root] = struct{}{}
		return nil
	}
	return s.applySessionChangesWithTree(ctx, nil, plan.snapshots, nil, plan.root, false, nil, nil)
}

// CommitSessionRemovalWithProjectless also removes an unreferenced projectless
// project in the same transaction. It returns the path for best-effort Trash
// cleanup only after the transaction has committed.
func (s *LiveSessions) CommitSessionRemovalWithProjectless(ctx context.Context, plan *SessionRemoval, store *ProjectlessStore) (string, error) {
	if plan == nil {
		return "", errors.New("session removal plan is required")
	}
	if len(plan.snapshots) == 0 || store == nil {
		return "", s.CommitSessionRemoval(ctx, plan)
	}
	removal := &projectlessRemoval{store: store}
	if err := s.applySessionChangesWithTree(ctx, nil, plan.snapshots, nil, plan.root, false, removal, nil); err != nil {
		return "", err
	}
	return removal.project.Path, nil
}

// SessionRemoved reports whether a task was removed during this process. The
// SaveTaskState owner must make its filter and any insertion under the same
// membership/write gate; this read alone does not make a later write atomic.
func (s *LiveSessions) SessionRemoved(key string) (bool, error) {
	id, err := wireuuid.Normalize(key)
	if err != nil {
		return false, err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	_, removed := s.removed[id]
	return removed, nil
}
