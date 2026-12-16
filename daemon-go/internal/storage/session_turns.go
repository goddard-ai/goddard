package storage

import (
	"bytes"
	"encoding/json"
	"errors"
)

// decodeSessionTurn implements the persisted AgentTurn and Checkpoint wire
// schemas. Legacy checkpoint totals stay at their serde defaults here; the
// separate legacy-state migration is responsible for recomputing them.
func decodeSessionTurn(raw []byte) (map[string]any, bool) {
	fields, err := strictFields(raw, "id", "turn_count", "status", "provider_turn_started", "provider_started_at", "provider_resume_at", "interruption", "started_at", "completed_at", "checkpoint")
	if err != nil {
		return nil, false
	}
	result, ok := decodeObject(filteredJSON(fields), fieldSpec{"id", "id", false}, fieldSpec{"turn_count", "uint", false}, fieldSpec{"status", "string", false}, fieldSpec{"provider_turn_started", "bool", true}, fieldSpec{"provider_started_at", "uint", true}, fieldSpec{"provider_resume_at", "string", true}, fieldSpec{"interruption", "string", true}, fieldSpec{"started_at", "uint", false}, fieldSpec{"completed_at", "uint", true})
	if !ok || !oneOf(result["status"].(string), "running", "completed", "failed", "interrupted") {
		return nil, false
	}
	if raw, exists := fields["provider_turn_started"]; exists && bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		return nil, false
	}
	if _, exists := result["provider_turn_started"]; !exists {
		result["provider_turn_started"] = false
	}
	if interruption, exists := result["interruption"]; exists && !oneOf(interruption.(string), "you", "daemon", "provider") {
		return nil, false
	}
	if _, exists := result["completed_at"]; !exists {
		result["completed_at"] = nil
	}
	result["checkpoint"] = nil
	if raw, exists := fields["checkpoint"]; exists && !bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		checkpoint, ok := decodeCheckpoint(raw)
		if !ok {
			return nil, false
		}
		result["checkpoint"] = checkpoint
	}
	return result, true
}

func decodeCheckpoint(raw []byte) (map[string]any, bool) {
	fields, err := strictFields(raw, "turn_count", "git_ref", "status", "files", "additions", "deletions", "created_at")
	if err != nil {
		return nil, false
	}
	result, ok := decodeObject(filteredJSON(fields), fieldSpec{"turn_count", "uint", false}, fieldSpec{"git_ref", "string", false}, fieldSpec{"status", "string", false}, fieldSpec{"additions", "uint", true}, fieldSpec{"deletions", "uint", true}, fieldSpec{"created_at", "uint", false})
	if !ok || !oneOf(result["status"].(string), "ready", "unavailable", "error") {
		return nil, false
	}
	for _, key := range []string{"additions", "deletions"} {
		if raw, exists := fields[key]; exists && bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
			return nil, false
		}
		if _, exists := result[key]; !exists {
			result[key] = uint64(0)
		}
	}
	files := []map[string]any{}
	if raw, exists := fields["files"]; exists {
		var valid bool
		files, valid = decodeArray(string(raw), func(raw []byte) (map[string]any, bool) {
			return decodeObject(raw, fieldSpec{"path", "string", false}, fieldSpec{"additions", "uint", false}, fieldSpec{"deletions", "uint", false})
		})
		if !valid {
			return nil, false
		}
	}
	result["files"] = files
	return result, true
}

func normalizeSessionTurns(detail map[string]json.RawMessage) (map[string]json.RawMessage, error) {
	result := make(map[string]json.RawMessage, len(detail))
	for key, value := range detail {
		result[key] = value
	}
	if raw, exists := detail["turns"]; exists {
		turns, ok := decodeArray(string(raw), decodeSessionTurn)
		if !ok {
			return nil, errors.New("invalid session turns")
		}
		result["turns"], _ = json.Marshal(turns)
	} else {
		result["turns"] = json.RawMessage("[]")
	}
	return result, nil
}
