package storage

import (
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// updateHistoricalCodexActivity applies a completed provider activity.
// The runtime event identifies the old turn; its source ID and host thread
// must agree before it can modify any historical block.
func updateHistoricalCodexActivity(turns, messages, blocks []map[string]json.RawMessage, product, runtime string, raw json.RawMessage, state *StableProjectionState, nowMillis uint64, newID func() (string, error)) ([]map[string]json.RawMessage, []map[string]any, error) {
	if state == nil || state.CodexThread == nil || *state.CodexThread == "" {
		return nil, nil, errors.New("late Codex activity requires thread reconciliation")
	}
	fields, err := strictFields(raw, "id", "method", "params")
	if err != nil || fields["id"] != nil || jsonString(fields["method"]) != "item/completed" {
		return nil, nil, errors.New("late structured output requires reconciliation")
	}
	params, err := strictFields(fields["params"], "threadId", "turnId", "item")
	if err != nil || jsonString(params["threadId"]) != *state.CodexThread {
		return nil, nil, errors.New("late Codex activity belongs to another thread")
	}
	// The host turn binds the transcript, but a same-thread native item may
	// belong to a different provider turn. Both identities must agree.
	native := jsonString(params["turnId"])
	textCursor, hasText := state.CodexTextCursors[runtime]
	reasoningCursor, hasReasoning := state.CodexReasoningCursors[runtime]
	if native == "" || (!hasText && !hasReasoning) ||
		(hasText && (textCursor.Thread != *state.CodexThread || textCursor.NativeTurn != native)) ||
		(hasReasoning && (reasoningCursor.Thread != *state.CodexThread || reasoningCursor.NativeTurn != native)) {
		return nil, nil, errors.New("late Codex activity turn ownership is unavailable")
	}
	item, err := strictFields(params["item"], "id", "type")
	source := jsonString(item["id"])
	itemType := jsonString(item["type"])
	if err != nil || !oneOf(itemType, "imageGeneration", "contextCompaction", "mcpToolCall", "dynamicToolCall", "collabAgentToolCall", "plan", "fileChange", "commandExecution", "webSearch") || source == "" {
		return nil, nil, errors.New("late structured output requires reconciliation")
	}
	matches := 0
	for _, turn := range turns {
		id, e := wireuuid.Normalize(jsonString(turn["id"]))
		if e != nil {
			return nil, nil, errors.New("invalid historical product turn")
		}
		if id == product {
			matches++
			if jsonString(turn["status"]) == "running" {
				return nil, nil, errors.New("historical product turn is still active")
			}
		}
	}
	if matches != 1 {
		return nil, nil, errors.New("historical product turn is unavailable")
	}
	var activity map[string]any
	var background []map[string]any
	switch itemType {
	case "imageGeneration":
		activity, err = codexGenerationActivity(params["item"], true)
	case "contextCompaction":
		activity = codexCompactionActivity(item["id"], true)
	case "webSearch":
		cursor, ok := state.CodexTextCursors[runtime]
		if !ok || cursor.Thread != *state.CodexThread || jsonString(params["turnId"]) != cursor.NativeTurn {
			return nil, nil, errors.New("late Codex search ownership is unavailable")
		}
		local := StableProjectionState{CodexCitations: cursor.Citations}
		activity, err = codexSearchActivity(params["item"], true, &local)
		if err == nil {
			cursor.Citations = local.CodexCitations
			state.CodexTextCursors[runtime] = cursor
			state.CodexTextCursorChanges[runtime] = &cursor
		}
	case "mcpToolCall", "dynamicToolCall", "collabAgentToolCall", "plan":
		if itemType == "collabAgentToolCall" {
			background, err = codexSubagentWork(params["item"], nowMillis)
			if err != nil {
				return nil, nil, err
			}
		}
		activity, err = codexMCPActivity(params["item"], true)
	case "fileChange":
		activity, err = codexFileChangeActivity(params["item"], true)
	case "commandExecution":
		if err := historicalCommandSourceSafe(turns, blocks, product, source); err != nil {
			return nil, nil, err
		}
		var work map[string]any
		activity, work, err = codexCommandActivity(params["item"], true, nowMillis)
		if work != nil {
			background = append(background, work)
		}
	}
	if err != nil {
		return nil, nil, err
	}
	encoded, err := json.Marshal(activity)
	if err != nil {
		return nil, nil, err
	}
	var replacement map[string]json.RawMessage
	if err = json.Unmarshal(encoded, &replacement); err != nil {
		return nil, nil, err
	}
	var foundBlock map[string]json.RawMessage
	var foundItems []map[string]json.RawMessage
	foundIndex := -1
	for _, block := range blocks {
		if jsonString(block["turn_id"]) != product {
			continue
		}
		items, err := stableBlockActivities(block)
		if err != nil {
			return nil, nil, err
		}
		for i, existing := range items {
			if jsonString(existing["source_id"]) != source {
				continue
			}
			if oneOf(itemType, "imageGeneration", "contextCompaction") && jsonString(existing["kind"]) != "tool" {
				return nil, nil, errors.New("historical activity kind changed")
			}
			if itemType == "webSearch" && jsonString(existing["kind"]) != "search" {
				return nil, nil, errors.New("historical activity kind changed")
			}
			if itemType == "fileChange" && jsonString(existing["kind"]) != "fileChange" {
				return nil, nil, errors.New("historical activity kind changed")
			}
			if foundIndex >= 0 {
				return nil, nil, errors.New("historical activity source is ambiguous")
			}
			id, e := wireuuid.Normalize(jsonString(existing["id"]))
			if e != nil {
				return nil, nil, errors.New("invalid historical activity identity")
			}
			replacement["id"], _ = json.Marshal(id)
			foundBlock, foundItems, foundIndex = block, items, i
		}
	}
	if foundIndex >= 0 {
		foundItems[foundIndex] = replacement
		stableSetBlockActivities(foundBlock, foundItems)
		return blocks, background, nil
	}
	boundary, insert, selected, err := historicalActivityBoundary(turns, messages, blocks, product)
	if err != nil {
		return nil, nil, err
	}
	id, err := newHistoricalActivityID(messages, blocks, newID)
	if err != nil {
		return nil, nil, err
	}
	replacement["id"], _ = json.Marshal(id)
	var activities []map[string]json.RawMessage
	if selected != nil {
		activities, err = stableBlockActivities(selected)
		if err != nil {
			return nil, nil, err
		}
	} else {
		selected = map[string]json.RawMessage{}
		selected["after_message"], _ = json.Marshal(boundary)
		selected["turn_id"], _ = json.Marshal(product)
		blocks = append(blocks, nil)
		copy(blocks[insert+1:], blocks[insert:])
		blocks[insert] = selected
	}
	stableSetBlockActivities(selected, append(activities, replacement))
	return blocks, background, nil
}

// A background-process key is shared across turns. A late completion cannot
// replace a process record if a later or unowned activity uses that key.
func historicalCommandSourceSafe(turns, blocks []map[string]json.RawMessage, product, source string) error {
	indices := make(map[string]int, len(turns))
	target := -1
	for i, turn := range turns {
		id, err := wireuuid.Normalize(jsonString(turn["id"]))
		if err != nil {
			return errors.New("invalid historical product turn")
		}
		if _, exists := indices[id]; exists {
			return errors.New("duplicate historical product turn")
		}
		indices[id] = i
		if id == product {
			target = i
		}
	}
	if target < 0 {
		return errors.New("historical product turn is unavailable")
	}
	for _, block := range blocks {
		items, err := stableBlockActivities(block)
		if err != nil {
			return err
		}
		for _, item := range items {
			if jsonString(item["source_id"]) != source {
				continue
			}
			turn := jsonString(block["turn_id"])
			id, err := wireuuid.Normalize(turn)
			if err != nil {
				return errors.New("historical process ownership is ambiguous")
			}
			index, ok := indices[id]
			if !ok || index > target {
				return errors.New("historical process belongs to a later turn")
			}
		}
	}
	return nil
}
