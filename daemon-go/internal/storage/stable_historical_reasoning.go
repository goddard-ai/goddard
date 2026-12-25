package storage

import (
	"bytes"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// historicalActivityBoundary establishes the old turn's final message anchor
// and an insertion point before any successor sharing that anchor.
func historicalActivityBoundary(turns, messages, blocks []map[string]json.RawMessage, productTurn string) (int, int, map[string]json.RawMessage, error) {
	indices := make(map[string]int, len(turns))
	target := -1
	for i, turn := range turns {
		id, err := wireuuid.Normalize(jsonString(turn["id"]))
		if err != nil {
			return 0, 0, nil, errors.New("invalid historical product turn")
		}
		if _, exists := indices[id]; exists {
			return 0, 0, nil, errors.New("duplicate historical product turn")
		}
		indices[id] = i
		if id == productTurn {
			target = i
		}
	}
	if target < 0 || jsonString(turns[target]["status"]) == "running" {
		return 0, 0, nil, errors.New("historical product turn is unavailable")
	}
	boundary := len(messages)
	lastTargetMessage := -1
	for i, message := range messages {
		id := jsonString(message["turn_id"])
		if id == "" {
			continue
		}
		id, err := wireuuid.Normalize(id)
		if err != nil {
			return 0, 0, nil, errors.New("invalid historical message turn")
		}
		index, ok := indices[id]
		if !ok {
			return 0, 0, nil, errors.New("historical message turn is unavailable")
		}
		if index == target {
			lastTargetMessage = i
		}
		if index > target && boundary == len(messages) {
			boundary = i
		}
		if index <= target && i >= boundary {
			return 0, 0, nil, errors.New("historical messages are out of turn order")
		}
	}
	var selected map[string]json.RawMessage
	insert := len(blocks)
	lastBoundaryTurn := -1
	for position, block := range blocks {
		var after uint64
		if json.Unmarshal(block["after_message"], &after) != nil || after > uint64(len(messages)) {
			return 0, 0, nil, errors.New("invalid historical activity position")
		}
		id := jsonString(block["turn_id"])
		if id == "" {
			if after == uint64(boundary) {
				return 0, 0, nil, errors.New("historical activity ownership is ambiguous")
			}
			continue
		}
		id, err := wireuuid.Normalize(id)
		if err != nil {
			return 0, 0, nil, errors.New("invalid historical activity turn")
		}
		index, ok := indices[id]
		if !ok || (index > target && after < uint64(boundary)) || (index <= target && after > uint64(boundary)) {
			return 0, 0, nil, errors.New("historical activities are out of turn order")
		}
		if after == uint64(boundary) {
			if index < lastBoundaryTurn {
				return 0, 0, nil, errors.New("historical activities are out of turn order")
			}
			lastBoundaryTurn = index
			if index > target && insert == len(blocks) {
				insert = position
			}
		}
		if id == productTurn && after == uint64(boundary) {
			if selected != nil {
				return 0, 0, nil, errors.New("historical activity position is ambiguous")
			}
			selected = block
		}
	}
	if selected == nil {
		// An unowned message at the end makes a new block's position uncertain.
		for i := lastTargetMessage + 1; i < boundary; i++ {
			if jsonString(messages[i]["turn_id"]) == "" {
				return 0, 0, nil, errors.New("historical message ownership is ambiguous")
			}
		}
	}
	return boundary, insert, selected, nil
}

func newHistoricalActivityID(messages, blocks []map[string]json.RawMessage, newID func() (string, error)) (string, error) {
	id, err := newID()
	if err != nil {
		return "", err
	}
	id, err = wireuuid.Normalize(id)
	if err != nil {
		return "", err
	}
	for _, message := range messages {
		if jsonString(message["id"]) == id {
			return "", errors.New("duplicate projected activity identity")
		}
	}
	for _, block := range blocks {
		existing, err := stableBlockActivities(block)
		if err != nil {
			return "", err
		}
		for _, item := range existing {
			if jsonString(item["id"]) == id {
				return "", errors.New("duplicate projected activity identity")
			}
		}
	}
	return id, nil
}

// appendStableHistoricalReasoning updates the settled turn at its verified
// message boundary, before any successor activity at the same position.
func appendStableHistoricalReasoning(turns, messages, blocks []map[string]json.RawMessage, productTurn, delta string, nowSeconds, nowMillis uint64, newID func() (string, error)) ([]map[string]json.RawMessage, error) {
	boundary, insert, selected, err := historicalActivityBoundary(turns, messages, blocks, productTurn)
	if err != nil {
		return nil, err
	}
	var activities []map[string]json.RawMessage
	if selected != nil {
		var err error
		activities, err = stableBlockActivities(selected)
		if err != nil {
			return nil, err
		}
	}
	if len(activities) > 0 && jsonString(activities[len(activities)-1]["kind"]) == "reasoning" {
		item := activities[len(activities)-1]
		var complete bool
		if json.Unmarshal(item["complete"], &complete) != nil || !complete {
			return nil, errors.New("historical reasoning activity is unavailable")
		}
		raw := bytes.TrimSpace(item["reasoning"])
		var reasoning map[string]json.RawMessage
		if len(raw) == 0 || bytes.Equal(raw, []byte("null")) || json.Unmarshal(raw, &reasoning) != nil || reasoning == nil {
			return nil, errors.New("historical reasoning activity is unavailable")
		}
		var content string
		if json.Unmarshal(reasoning["content"], &content) != nil {
			return nil, errors.New("invalid historical reasoning content")
		}
		reasoning["content"], _ = json.Marshal(content + delta)
		reasoning["finished_at_ms"], _ = json.Marshal(nowMillis)
		item["reasoning"], _ = json.Marshal(reasoning)
		item["complete"] = json.RawMessage("true")
		stableSetBlockActivities(selected, activities)
		return blocks, nil
	}
	id, err := newHistoricalActivityID(messages, blocks, newID)
	if err != nil {
		return nil, err
	}
	encoded, _ := json.Marshal(map[string]any{"id": id, "source_id": nil, "kind": "reasoning", "title": "Reasoning", "detail": nil, "failed": false, "complete": true, "reasoning": map[string]any{"content": delta, "started_at_ms": nowSeconds * 1000, "finished_at_ms": nowMillis}})
	var item map[string]json.RawMessage
	if err := json.Unmarshal(encoded, &item); err != nil {
		return nil, err
	}
	if selected == nil {
		selected = map[string]json.RawMessage{}
		selected["after_message"], _ = json.Marshal(boundary)
		selected["turn_id"], _ = json.Marshal(productTurn)
		blocks = append(blocks, nil)
		copy(blocks[insert+1:], blocks[insert:])
		blocks[insert] = selected
	}
	activities = append(activities, item)
	stableSetBlockActivities(selected, activities)
	return blocks, nil
}
