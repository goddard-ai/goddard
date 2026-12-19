package storage

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"reflect"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// SetDesktopQueuedPrompt commits one desktop follow-up with the task's normal
// optimistic write fence. It does not deliver the follow-up to a provider.
func (s *LiveSessions) SetDesktopQueuedPrompt(ctx context.Context, task, id string, raw json.RawMessage) error {
	id, err := wireuuid.Normalize(id)
	if err != nil || id == "00000000-0000-0000-0000-000000000000" {
		return errors.New("queued prompt requires an id")
	}
	snapshot, columns, err := s.BeginSessionUpdate(ctx, task)
	if err != nil {
		return err
	}
	if !sessionDetailLoaded(snapshot) || metadataBool(snapshot, "incognito") || metadataBool(snapshot, "boss_managed") || !sessionStarted(snapshot) {
		return errors.New("task does not support durable desktop follow-ups")
	}
	queue, err := savedQueue(snapshot)
	if err != nil {
		return err
	}
	var messages []map[string]json.RawMessage
	if json.Unmarshal(snapshot["messages"], &messages) != nil {
		return errors.New("invalid messages")
	}
	sent := false
	for _, message := range messages {
		if jsonString(message["id"]) == id {
			sent = true
			break
		}
	}
	deleting := len(bytes.TrimSpace(raw)) == 0 || bytes.Equal(bytes.TrimSpace(raw), []byte("null"))
	items := make([]json.RawMessage, 0, len(queue)+1)
	changed := false
	if deleting {
		for _, item := range queue {
			if item.id == id && item.durable {
				changed = true
				continue
			}
			items = append(items, item.raw)
		}
		if !changed && sent {
			return errors.New("the queued prompt has already been sent")
		}
	} else {
		value, ok := decodeQueuedMessage(raw)
		if !ok || value["id"] != id || value["hidden"] == true || value["source"] != nil || strings.TrimSpace(value["content"].(string)) == "" || columns.ArchivedAt != nil {
			return errors.New("invalid desktop follow-up")
		}
		if sent {
			return nil
		}
		value["durable"] = true
		encoded, err := json.Marshal(value)
		if err != nil {
			return err
		}
		found := false
		for _, item := range queue {
			if item.id != id {
				items = append(items, item.raw)
				continue
			}
			found = true
			previous, ok := decodeQueuedMessage(item.raw)
			if !ok {
				return errors.New("invalid queued message")
			}
			if previous["source"] != nil {
				return errors.New("queued prompt id is already in use")
			}
			if item.durable {
				if !reflect.DeepEqual(previous, value) {
					return errors.New("queued prompt id was reused")
				}
				items = append(items, item.raw)
			} else {
				items = append(items, encoded)
				changed = true
			}
		}
		if !found {
			items = append(items, encoded)
			changed = true
		}
	}
	if !changed {
		return nil
	}
	candidate := cloneSession(snapshot)
	candidate["queued_messages"], err = json.Marshal(items)
	if err != nil {
		return err
	}
	return s.ApplySessionUpdates(ctx, []LiveSessionChange{{Expected: snapshot, Candidate: candidate, Columns: columns}})
}
