package storage

import (
	"context"
	"encoding/json"
)

// RenameFriendSessions changes only the peer label. Use the same optimistic
// batch as other catalog edits so a stale row cannot overwrite a live turn.
func (s *LiveSessions) RenameFriendSessions(ctx context.Context, peer, name string) error {
	type target struct {
		id     string
		loaded bool
	}
	var targets []target
	s.mu.Lock()
	for _, id := range s.order {
		session := s.sessions[id]
		if metadataString(session, "friend_peer_id") == peer && peer != "" && metadataString(session, "friend_peer_name") != name {
			targets = append(targets, target{id, sessionDetailLoaded(session)})
		}
	}
	s.mu.Unlock()
	label, err := json.Marshal(name)
	if err != nil {
		return err
	}
	changes := make([]LiveSessionChange, 0, len(targets))
	for _, item := range targets {
		begin := s.BeginColdSessionUpdate
		if item.loaded {
			begin = s.BeginSessionUpdate
		}
		original, columns, err := begin(ctx, item.id)
		if err != nil {
			return err
		}
		if columns.FriendPeerID == nil || *columns.FriendPeerID != peer {
			return ErrSessionWriteConflict
		}
		next := cloneSession(original)
		next["friend_peer_name"] = label
		columns.FriendPeerName = &name
		changes = append(changes, LiveSessionChange{Expected: original, Candidate: next, Columns: columns})
	}
	if len(changes) == 0 {
		return nil
	}
	return s.ApplySessionUpdates(ctx, changes)
}
