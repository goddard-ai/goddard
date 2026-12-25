package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"reflect"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// mergeSessionDetail applies Rust's hydration merge to already decoded,
// canonical AgentSession JSON. It is not a session decoder: callers must
// validate and normalize both inputs before using the result as live state.
func mergeSessionDetail(skeleton, detail map[string]json.RawMessage, messages []map[string]any) (map[string]json.RawMessage, error) {
	var err error
	detail, err = normalizeDetailRuntime(detail)
	if err != nil {
		return nil, err
	}
	detail, err = normalizeQueuedMessages(detail)
	if err != nil {
		return nil, err
	}
	detail, err = normalizeTranscriptBlocks(detail)
	if err != nil {
		return nil, err
	}
	detail, err = normalizeSessionTurns(detail)
	if err != nil {
		return nil, err
	}
	detail, err = normalizeProviderCursors(detail)
	if err != nil {
		return nil, err
	}
	result := make(map[string]json.RawMessage, len(skeleton))
	for key, value := range skeleton {
		result[key] = append(json.RawMessage(nil), value...)
	}
	uintField := func(fields map[string]json.RawMessage, key string) (uint64, error) {
		var n uint64
		if raw, ok := fields[key]; ok {
			if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &n) != nil {
				return 0, errors.New("invalid " + key)
			}
		}
		return n, nil
	}
	currentRevision, err := uintField(skeleton, "metadata_revision")
	if err != nil {
		return nil, err
	}
	storedRevision, err := uintField(detail, "metadata_revision")
	if err != nil {
		return nil, err
	}
	config := skeleton
	if storedRevision > currentRevision {
		config = detail
	}
	copyOptional := func(source map[string]json.RawMessage, key string) {
		if value, ok := source[key]; ok && !bytes.Equal(bytes.TrimSpace(value), []byte("null")) {
			result[key] = append(json.RawMessage(nil), value...)
		} else {
			delete(result, key)
		}
	}
	for _, key := range []string{"provider", "runtime_mode", "model", "reasoning_effort", "service_tier", "context_window", "auto_route", "route_decision"} {
		copyOptional(config, key)
	}
	if len(result["provider"]) == 0 || len(result["runtime_mode"]) == 0 {
		return nil, errors.New("missing session configuration")
	}
	// A cold catalog skeleton carries a null placeholder for this detail-only
	// field. Keep a live goal if one is already present; otherwise hydrate it
	// from the saved session before a later write can erase it.
	if raw := bytes.TrimSpace(skeleton["thread_goal"]); len(raw) == 0 || bytes.Equal(raw, []byte("null")) {
		copyOptional(detail, "thread_goal")
	}
	for _, key := range []string{"workspace", "side_chat_of", "antigravity_acp", "suspended_provider_sessions", "pending_provider_context", "context_usage", "runtime_event_cursor", "quarantined", "details_pruned"} {
		copyOptional(detail, key)
	}
	if value, ok := detail["provider_cursor"]; ok {
		result["provider_cursor"] = append(json.RawMessage(nil), value...)
	} else {
		result["provider_cursor"] = json.RawMessage("null")
	}
	for _, key := range []string{"transcript_blocks", "turns"} {
		if value, ok := detail[key]; ok {
			result[key] = append(json.RawMessage(nil), value...)
		} else {
			result[key] = json.RawMessage("[]")
		}
	}
	var currentTitle, storedTitle *string
	_ = json.Unmarshal(skeleton["auto_title"], &currentTitle)
	_ = json.Unmarshal(detail["auto_title"], &storedTitle)
	var prompt bool
	_ = json.Unmarshal(detail["auto_title_is_prompt"], &prompt)
	if prompt && reflect.DeepEqual(currentTitle, storedTitle) {
		result["auto_title_is_prompt"] = json.RawMessage("true")
	} else {
		delete(result, "auto_title_is_prompt")
	}
	generation, err := uintField(detail, "history_generation")
	if err != nil {
		return nil, err
	}
	setUintField(result, "history_generation", generation)
	if storedRevision > currentRevision {
		currentRevision = storedRevision
	}
	setUintField(result, "metadata_revision", currentRevision)
	var currentActivation, storedActivation *configActivation
	if raw := skeleton["config_activation"]; len(raw) > 0 {
		currentActivation = decodeActivation(string(raw))
	}
	if raw := detail["config_activation"]; len(raw) > 0 {
		storedActivation = decodeActivation(string(raw))
	}
	if currentActivation == nil || (storedActivation != nil && (storedActivation.Generation > currentActivation.Generation || (storedActivation.Generation == currentActivation.Generation && storedActivation.Revision > currentActivation.Revision))) {
		currentActivation = storedActivation
	}
	if currentActivation == nil {
		delete(result, "config_activation")
	} else {
		result["config_activation"], _ = json.Marshal(currentActivation)
	}
	var boss, storedBoss bool
	_ = json.Unmarshal(skeleton["boss_managed"], &boss)
	_ = json.Unmarshal(detail["boss_managed"], &storedBoss)
	if boss || storedBoss {
		result["boss_managed"] = json.RawMessage("true")
	} else {
		delete(result, "boss_managed")
	}
	var currentPlanning, storedPlanning *sessionPlanning
	if raw := skeleton["planning"]; len(raw) > 0 {
		currentPlanning = decodePlanning(string(raw))
	}
	if raw := detail["planning"]; len(raw) > 0 {
		storedPlanning = decodePlanning(string(raw))
	}
	if currentPlanning == nil {
		currentPlanning = storedPlanning
	} else if storedPlanning != nil && storedPlanning.FinalizedAt != nil && (currentPlanning.FinalizedAt == nil || *storedPlanning.FinalizedAt > *currentPlanning.FinalizedAt) {
		currentPlanning.FinalizedAt = storedPlanning.FinalizedAt
	}
	if currentPlanning == nil {
		delete(result, "planning")
	} else {
		result["planning"], _ = json.Marshal(currentPlanning)
	}
	var environment string
	_ = json.Unmarshal(detail["environment"], &environment)
	var sandboxed bool
	_ = json.Unmarshal(detail["sandboxed"], &sandboxed)
	if (environment == "" || environment == "local") && sandboxed {
		environment = "sandbox"
	}
	if environment == "" || environment == "local" {
		delete(result, "environment")
	} else {
		result["environment"], _ = json.Marshal(environment)
	}
	if messages == nil {
		messages = []map[string]any{}
	}
	encoded, err := json.Marshal(messages)
	if err != nil {
		return nil, err
	}
	result["messages"] = encoded
	var queue []json.RawMessage
	if value, exists := detail["queued_messages"]; exists && json.Unmarshal(value, &queue) != nil {
		return nil, errors.New("invalid queued messages")
	}
	ids := make(map[string]bool, len(messages))
	for _, message := range messages {
		if id, ok := message["id"].(string); ok {
			ids[id] = true
		}
	}
	kept := make([]json.RawMessage, 0, len(queue))
	for _, item := range queue {
		var entry struct {
			ID string `json:"id"`
		}
		if json.Unmarshal(item, &entry) != nil {
			return nil, errors.New("invalid queued message")
		}
		id, err := wireuuid.Normalize(entry.ID)
		if err != nil {
			return nil, err
		}
		if !ids[id] {
			kept = append(kept, item)
		}
	}
	if len(kept) == 0 {
		delete(result, "queued_messages")
	} else {
		result["queued_messages"], _ = json.Marshal(kept)
	}
	delete(result, "detail_loaded")
	return result, nil
}

func setUintField(fields map[string]json.RawMessage, key string, value uint64) {
	if value == 0 {
		delete(fields, key)
	} else {
		fields[key], _ = json.Marshal(value)
	}
}
