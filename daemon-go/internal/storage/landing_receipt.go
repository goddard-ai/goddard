package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"time"
)

// SaveLandingReceipt appends progress or settles its existing system row
// without importing unrelated presentation fields from the client.
func (s *LiveSessions) SaveLandingReceipt(ctx context.Context, task string, generation uint64, raw json.RawMessage, settled bool) error {
	message, ok := decodeEmbeddedMessage(raw)
	if !ok || message["id"] == "00000000-0000-0000-0000-000000000000" || message["role"] != "system" || message["turn_id"] != nil {
		return errors.New("invalid landing receipt")
	}
	if notice, ok := message["notice"].(map[string]any); ok && notice["type"] != "landed" {
		return errors.New("invalid landing receipt")
	}
	receipt := messageFieldsForLanding(message)
	for attempt := 0; ; attempt++ {
		err := s.saveLandingReceipt(ctx, task, generation, receipt, settled)
		if !errors.Is(err, ErrSessionWriteConflict) || attempt == 4 {
			return err
		}
		select {
		case <-ctx.Done():
			return ctx.Err()
		case <-time.After(5 * time.Millisecond):
		}
	}
}

func messageFieldsForLanding(message map[string]any) sessionFields {
	result := make(sessionFields)
	for _, key := range []string{"id", "role", "content", "turn_id", "created_at", "notice"} {
		if value, ok := message[key]; ok {
			result[key], _ = json.Marshal(value)
		}
	}
	result["streaming"] = json.RawMessage("false")
	return result
}

func (s *LiveSessions) saveLandingReceipt(ctx context.Context, task string, generation uint64, receipt sessionFields, settled bool) error {
	live, err := s.Get(task)
	if err != nil || live == nil {
		return err
	}
	current, err := saveUint(live, "history_generation")
	if err != nil || current != generation {
		return err
	}
	snapshot, columns, err := s.BeginSessionUpdate(ctx, task)
	if errors.Is(err, sql.ErrNoRows) {
		return nil
	}
	if err != nil || columns.HistoryGeneration != generation {
		return err
	}
	rows, err := savedObjects(snapshot, "messages")
	if err != nil {
		return err
	}
	id := metadataString(receipt, "id")
	found := false
	for _, row := range rows {
		if metadataString(row, "id") != id {
			continue
		}
		if !settled || metadataString(row, "role") != "system" || saveNonNull(row["turn_id"]) || saveNonNull(row["notice"]) {
			return nil
		}
		copySaveField(row, receipt, "content")
		copySaveField(row, receipt, "notice")
		found = true
		break
	}
	if !found {
		if settled {
			return nil
		}
		rows = append(rows, receipt)
	}
	candidate := cloneSession(snapshot)
	candidate["messages"], err = json.Marshal(rows)
	if err != nil {
		return err
	}
	return s.ApplySessionUpdates(ctx, []LiveSessionChange{{Expected: snapshot, Candidate: candidate, Columns: columns}})
}

// preserveSettledLandingReceipts keeps daemon-saved terminal receipts in a
// desktop snapshot captured before settlement in the same history generation.
func preserveSettledLandingReceipts(existing, incoming sessionFields) error {
	oldGeneration, err := saveUint(existing, "history_generation")
	if err != nil {
		return err
	}
	newGeneration, err := saveUint(incoming, "history_generation")
	if err != nil || newGeneration != oldGeneration {
		return err
	}
	existingMessages, err := savedObjects(existing, "messages")
	if err != nil {
		return err
	}
	var landed []sessionFields
	for _, message := range existingMessages {
		var notice struct{ Type string }
		if metadataString(message, "role") == "system" && !saveNonNull(message["turn_id"]) &&
			json.Unmarshal(message["notice"], &notice) == nil && notice.Type == "landed" {
			landed = append(landed, message)
		}
	}
	if len(landed) == 0 {
		return nil
	}
	messages, err := savedObjects(incoming, "messages")
	if err != nil {
		return err
	}
	index := make(map[string]int, len(messages))
	for i, message := range messages {
		index[metadataString(message, "id")] = i
	}
	for _, message := range landed {
		if i, exists := index[metadataString(message, "id")]; exists {
			messages[i] = message
		} else {
			messages = append(messages, message)
		}
	}
	incoming["messages"], err = json.Marshal(messages)
	return err
}
