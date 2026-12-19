package storage

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// CancelAgentQueuedPrompt removes a persisted agent-owned queued prompt and
// returns the remaining agent queue. The caller must serialize any in-memory
// delivery owner and publish the returned queue after the commit.
func (s *LiveSessions) CancelAgentQueuedPrompt(ctx context.Context, task, queuedID string, now uint64) ([]json.RawMessage, error) {
	id, err := wireuuid.Normalize(queuedID)
	if err != nil {
		return nil, err
	}
	snapshot, columns, err := s.BeginSessionUpdate(ctx, task)
	if err != nil {
		return nil, err
	}
	if !sessionDetailLoaded(snapshot) {
		return nil, errors.New("task detail is unavailable")
	}
	queue, err := savedQueue(snapshot)
	if err != nil {
		return nil, err
	}
	kept := make([]json.RawMessage, 0, len(queue))
	agent := make([]json.RawMessage, 0, len(queue))
	removed := false
	for _, item := range queue {
		value, ok := decodeQueuedMessage(item.raw)
		if !ok {
			return nil, errors.New("invalid queued message")
		}
		_, isAgent := value["source"]
		if item.id == id && !removed {
			if !isAgent {
				return nil, fmt.Errorf("queued message %s is owned by the client, not the daemon", id)
			}
			removed = true
			continue
		}
		kept = append(kept, item.raw)
		if isAgent {
			agent = append(agent, item.raw)
		}
	}
	if !removed {
		return agent, nil
	}
	candidate := cloneSession(snapshot)
	candidate["queued_messages"], err = json.Marshal(kept)
	if err != nil {
		return nil, err
	}
	columns.UpdatedAt = now
	candidate["updated_at"], err = json.Marshal(now)
	if err != nil {
		return nil, err
	}
	if err = s.ApplySessionUpdates(ctx, []LiveSessionChange{{Expected: snapshot, Candidate: candidate, Columns: columns}}); err != nil {
		return nil, err
	}
	return agent, nil
}
