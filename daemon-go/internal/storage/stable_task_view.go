package storage

import (
	"context"
	"encoding/json"
	"errors"
)

// TaskViewSnapshot captures a view while the caller owns the runtime route.
// Compact requests never hydrate transcript details.
func (a *ManagedStableAttachment) TaskViewSnapshot(ctx context.Context, detail, compact bool) (map[string]json.RawMessage, bool, error) {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed {
		return nil, false, errors.New("stable runtime attachment is closed")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return nil, false, errors.New("stable runtime attachment was replaced")
	}
	var session map[string]json.RawMessage
	var err error
	if compact {
		session, err = a.manager.live.Get(a.taskID)
	} else {
		session, err = a.manager.live.Hydrate(ctx, a.taskID)
	}
	if err != nil {
		return nil, false, err
	}
	if session == nil {
		return nil, false, errors.New("task no longer exists")
	}
	status := jsonString(session["status"])
	settle := !oneOf(status, "connecting", "working", "waiting", "background")
	if compact || (!detail && !settle) {
		summary := sessionListProjection(session)
		var turns []json.RawMessage
		if raw := session["turns"]; len(raw) > 0 {
			if err = json.Unmarshal(raw, &turns); err != nil {
				return nil, false, err
			}
		}
		if len(turns) > 0 {
			summary["turns"], _ = json.Marshal(turns[len(turns)-1:])
		}
		if raw, ok := session["queued_messages"]; ok {
			summary["queued_messages"] = append(json.RawMessage(nil), raw...)
		}
		session = summary
	}
	delete(session, "runtime_event_cursor")
	return session, settle, nil
}
