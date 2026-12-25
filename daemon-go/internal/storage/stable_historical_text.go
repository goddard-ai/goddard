package storage

import (
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type stableHistoricalTextChange struct {
	MessageID string `json:"messageId"`
	TurnID    string `json:"turnId"`
	Inserted  bool   `json:"inserted"`
}

// insertStableHistoricalText updates a settled turn without moving later turns
// or their activity blocks. Its inputs belong to a detached projection.
func insertStableHistoricalText(turns, messages, blocks []map[string]json.RawMessage, productTurn, delta string, now uint64, newID func() (string, error), change *stableHistoricalTextChange) ([]map[string]json.RawMessage, []map[string]json.RawMessage, error) {
	indices := make(map[string]int, len(turns))
	target := -1
	for i, turn := range turns {
		id, err := wireuuid.Normalize(jsonString(turn["id"]))
		if err != nil {
			return nil, nil, errors.New("invalid historical product turn")
		}
		if _, duplicate := indices[id]; duplicate {
			return nil, nil, errors.New("duplicate historical product turn")
		}
		indices[id] = i
		if id == productTurn {
			target = i
		}
	}
	if target < 0 {
		return nil, nil, errors.New("historical product turn is unavailable")
	}
	if jsonString(turns[target]["status"]) == "running" {
		return nil, nil, errors.New("historical product turn is still active")
	}
	if delta == "" {
		return messages, blocks, nil
	}
	insert, lastOld := len(messages), -1
	for i, message := range messages {
		id := jsonString(message["turn_id"])
		if id == "" {
			continue
		}
		id, err := wireuuid.Normalize(id)
		if err != nil {
			return nil, nil, errors.New("invalid historical message turn")
		}
		index, ok := indices[id]
		if !ok {
			return nil, nil, errors.New("historical message turn is unavailable")
		}
		if index > target && insert == len(messages) {
			insert = i
		}
		if index <= target && i >= insert {
			return nil, nil, errors.New("historical messages are out of turn order")
		}
		if index == target {
			lastOld = i
		}
	}
	boundary := false
	for _, block := range blocks {
		var after uint64
		if json.Unmarshal(block["after_message"], &after) != nil || after > uint64(len(messages)) {
			return nil, nil, errors.New("invalid historical activity position")
		}
		id := jsonString(block["turn_id"])
		if id == "" {
			if after == uint64(insert) {
				return nil, nil, errors.New("historical activity ownership is ambiguous")
			}
			continue
		}
		id, err := wireuuid.Normalize(id)
		if err != nil {
			return nil, nil, errors.New("invalid historical activity turn")
		}
		index, ok := indices[id]
		if !ok {
			return nil, nil, errors.New("historical activity turn is unavailable")
		}
		if (index > target && after < uint64(insert)) || (index <= target && after > uint64(insert)) {
			return nil, nil, errors.New("historical activities are out of turn order")
		}
		if after == uint64(insert) && id == productTurn {
			boundary = true
		}
	}
	if lastOld == insert-1 && lastOld >= 0 && jsonString(messages[lastOld]["role"]) == "assistant" {
		content := jsonString(messages[lastOld]["content"])
		if !boundary || stableTextRejoins(content, delta) {
			messageID, err := wireuuid.Normalize(jsonString(messages[lastOld]["id"]))
			if err != nil {
				return nil, nil, errors.New("invalid historical message identity")
			}
			messages[lastOld]["content"], _ = json.Marshal(content + delta)
			if change != nil {
				*change = stableHistoricalTextChange{MessageID: messageID, TurnID: productTurn}
			}
			return messages, blocks, nil
		}
	}
	id, err := newID()
	if err != nil {
		return nil, nil, err
	}
	id, err = wireuuid.Normalize(id)
	if err != nil {
		return nil, nil, err
	}
	for _, message := range messages {
		if jsonString(message["id"]) == id {
			return nil, nil, errors.New("duplicate projected message identity")
		}
	}
	encoded, _ := json.Marshal(map[string]any{"id": id, "role": "assistant", "content": delta, "created_at": now, "streaming": false, "turn_id": productTurn})
	var message map[string]json.RawMessage
	if err := json.Unmarshal(encoded, &message); err != nil {
		return nil, nil, err
	}
	for _, block := range blocks {
		var after uint64
		_ = json.Unmarshal(block["after_message"], &after)
		id := jsonString(block["turn_id"])
		if id != "" {
			id, err = wireuuid.Normalize(id)
			if err != nil {
				return nil, nil, errors.New("invalid historical activity turn")
			}
		}
		if after > uint64(insert) || (after == uint64(insert) && indices[id] > target) {
			block["after_message"], _ = json.Marshal(after + 1)
		}
	}
	messages = append(messages, nil)
	copy(messages[insert+1:], messages[insert:])
	messages[insert] = message
	if change != nil {
		*change = stableHistoricalTextChange{MessageID: id, TurnID: productTurn, Inserted: true}
	}
	return messages, blocks, nil
}
