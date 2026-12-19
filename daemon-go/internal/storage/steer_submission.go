package storage

import (
	"context"
	"encoding/json"
	"errors"
	"reflect"
	"sort"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// RecordUserSteerSubmission persists a visible steer before delivery and
// reports whether it is still queued. The caller supplies a stable identity
// and serializes runtime ownership; this method does not contact a provider.
func (s *LiveSessions) RecordUserSteerSubmission(ctx context.Context, task, prompt string, raw json.RawMessage, requireBoss bool, now uint64) (bool, error) {
	return s.recordUserSteerSubmission(ctx, task, prompt, raw, requireBoss, false, now)
}

// RecordOrdinaryUserSteerSubmission fences Boss chats until their rotation
// and successor routing are owned by this daemon. Check the same snapshot
// that is used for the queue write, not a preliminary backend lookup.
func (s *LiveSessions) RecordOrdinaryUserSteerSubmission(ctx context.Context, task, prompt string, raw json.RawMessage, now uint64) (bool, error) {
	return s.recordUserSteerSubmission(ctx, task, prompt, raw, false, true, now)
}

func (s *LiveSessions) recordUserSteerSubmission(ctx context.Context, task, prompt string, raw json.RawMessage, requireBoss, ordinaryOnly bool, now uint64) (bool, error) {
	queued, ok := decodeQueuedMessage(raw)
	if !ok || queued["source"] != nil || queued["hidden"] == true || queued["content"] != prompt || queued["id"] == "00000000-0000-0000-0000-000000000000" {
		return false, errors.New("a steer must carry a visible user submission")
	}
	id := queued["id"].(string)
	if _, err := wireuuid.Normalize(id); err != nil {
		return false, err
	}
	snapshot, columns, err := s.BeginSessionUpdate(ctx, task)
	if err != nil {
		return false, err
	}
	if !sessionDetailLoaded(snapshot) {
		return false, errors.New("task detail is unavailable")
	}
	if requireBoss && (!metadataBool(snapshot, "boss_managed") || saveNonNull(snapshot["planning"])) {
		return false, errors.New("steer submission target is not a Boss chat")
	}
	if ordinaryOnly && metadataBool(snapshot, "boss_managed") {
		return false, errors.New("Boss-managed steering is unavailable")
	}
	if columns.ArchivedAt != nil {
		return false, errors.New("task is archived; reopen it before steering")
	}
	entries, err := savedQueue(snapshot)
	if err != nil {
		return false, err
	}
	var existing *savedQueueItem
	for i := range entries {
		if entries[i].id == id {
			existing = &entries[i]
			break
		}
	}
	durable, _ := queued["durable"].(bool)
	var messages []map[string]json.RawMessage
	if json.Unmarshal(snapshot["messages"], &messages) != nil {
		return false, errors.New("invalid task transcript")
	}
	for _, message := range messages {
		if jsonString(message["id"]) != id {
			continue
		}
		if jsonString(message["role"]) != "user" || (!durable && jsonString(message["content"]) != prompt) {
			return false, errors.New("steer submission id was reused with different content")
		}
		if saveNonNull(message["turn_id"]) || existing == nil {
			return false, nil
		}
		break
	}
	if existing != nil {
		previous, ok := decodeQueuedMessage(existing.raw)
		if !ok {
			return false, errors.New("invalid queued message")
		}
		if !(existing.durable && durable) {
			for _, key := range []string{"content", "display_content", "attachments", "atoms"} {
				if !reflect.DeepEqual(previous[key], queued[key]) {
					return false, errors.New("steer submission id was reused with different content")
				}
			}
		}
		return true, nil
	}
	if durable {
		return false, errors.New("the saved follow-up no longer exists")
	}
	encoded, err := json.Marshal(queued)
	if err != nil {
		return false, err
	}
	entries = append(entries, savedQueueItem{raw: encoded, id: id, createdAt: queued["created_at"].(uint64)})
	sort.SliceStable(entries, func(i, j int) bool { return entries[i].createdAt < entries[j].createdAt })
	values := make([]json.RawMessage, len(entries))
	for i := range entries {
		values[i] = entries[i].raw
	}
	candidate := cloneSession(snapshot)
	candidate["queued_messages"], err = json.Marshal(values)
	if err != nil {
		return false, err
	}
	columns.UpdatedAt = now
	candidate["updated_at"], err = json.Marshal(now)
	if err != nil {
		return false, err
	}
	if err = s.ApplySessionUpdates(ctx, []LiveSessionChange{{Expected: snapshot, Candidate: candidate, Columns: columns}}); err != nil {
		return false, err
	}
	return true, nil
}
