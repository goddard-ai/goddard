package storage

import (
	"bytes"
	"encoding/json"
	"errors"
)

// normalizeDetailRuntime validates and canonicalizes the runtime fields used
// by hydration. Other AgentSession fields still need independent validation.
func normalizeDetailRuntime(detail map[string]json.RawMessage) (map[string]json.RawMessage, error) {
	result := make(map[string]json.RawMessage, len(detail))
	for key, value := range detail {
		result[key] = value
	}
	for _, key := range []string{"provider", "runtime_mode"} {
		raw, exists := detail[key]
		if !exists {
			return nil, errors.New("missing " + key)
		}
		var value string
		if json.Unmarshal(raw, &value) != nil || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
			return nil, errors.New("invalid " + key)
		}
		if key == "provider" {
			var ok bool
			value, ok = canonicalProvider(value)
			if !ok {
				return nil, errors.New("invalid provider")
			}
		} else {
			if value == "plan" {
				value = "ask"
			}
			if !oneOf(value, "ask", "autoAcceptEdits", "auto", "fullAccess") {
				return nil, errors.New("invalid runtime_mode")
			}
		}
		result[key], _ = json.Marshal(value)
	}
	for _, key := range []string{"auto_title_is_prompt", "antigravity_acp", "sandboxed", "auto_route", "quarantined", "boss_managed", "details_pruned"} {
		if raw, exists := detail[key]; exists {
			var value bool
			if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &value) != nil {
				return nil, errors.New("invalid " + key)
			}
			if !value {
				delete(result, key)
			}
		}
	}
	for _, key := range []string{"auto_title", "model", "reasoning_effort", "service_tier", "context_window", "pending_provider_context"} {
		if raw, exists := detail[key]; exists {
			if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
				delete(result, key)
				continue
			}
			var value string
			if json.Unmarshal(raw, &value) != nil {
				return nil, errors.New("invalid " + key)
			}
		}
	}
	if raw, exists := detail["environment"]; exists {
		var value string
		if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &value) != nil || !oneOf(value, "local", "sandbox", "cloud") {
			return nil, errors.New("invalid environment")
		}
		if value == "local" {
			delete(result, "environment")
		}
	}
	for _, key := range []string{"config_activation", "planning", "runtime_event_cursor", "context_usage"} {
		raw, exists := detail[key]
		if !exists {
			continue
		}
		if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
			delete(result, key)
			continue
		}
		var value any
		switch key {
		case "config_activation":
			value = decodeActivation(string(raw))
			if value.(*configActivation) == nil {
				return nil, errors.New("invalid " + key)
			}
		case "planning":
			value = decodePlanning(string(raw))
			if value.(*sessionPlanning) == nil {
				return nil, errors.New("invalid " + key)
			}
		case "runtime_event_cursor":
			value = decodeRuntimeCursor(string(raw))
			if value.(*runtimeCursor) == nil {
				return nil, errors.New("invalid " + key)
			}
		case "context_usage":
			decoded, ok := decodeObject(raw, fieldSpec{"tokens", "uint", false}, fieldSpec{"window", "uint", true})
			if !ok {
				return nil, errors.New("invalid " + key)
			}
			value = decoded
		}
		result[key], _ = json.Marshal(value)
	}
	return result, nil
}

// decodeDetailFields is the current partial AgentSession decoder. It rejects
// duplicate known session fields before applying the field decoders that have
// been ported so far. Unported fields are retained but not validated, so the
// result must not yet be treated as a complete decoded AgentSession.
func decodeDetailFields(raw []byte) (map[string]json.RawMessage, error) {
	fields, err := strictFields(raw, "id", "metadata_revision", "history_generation", "title", "auto_title", "auto_title_is_prompt", "project_id", "workspace", "workspace_moved_from", "friend_peer_id", "friend_peer_name", "workspace_move", "side_chat_of", "spawn_group_root", "provider", "antigravity_acp", "model", "pending_model_switch", "runtime_mode", "environment", "sandboxed", "reasoning_effort", "service_tier", "context_window", "config_activation", "agent_preset", "auto_route", "route_decision", "phase", "status", "created_at", "updated_at", "last_reply_at", "archived_at", "pinned_at", "dormant_at", "dormant_exempt_until", "quarantined", "landed_at", "work_activity", "incognito", "agent_rename_allowed", "boss_managed", "planning", "provider_cursor", "suspended_provider_sessions", "pending_provider_context", "available_commands", "thread_goal", "context_usage", "runtime_event_cursor", "provider_session_id", "messages", "transcript_blocks", "turns", "queued_messages", "details_pruned", "detail_loaded")
	if err != nil {
		return nil, err
	}
	fields, err = normalizeDetailIdentity(fields)
	if err != nil {
		return nil, err
	}
	fields, err = normalizeDetailAuxiliary(fields)
	if err != nil {
		return nil, err
	}
	fields, err = normalizeDetailRuntime(fields)
	if err != nil {
		return nil, err
	}
	fields, err = normalizeProviderCursors(fields)
	if err != nil {
		return nil, err
	}
	fields, err = normalizeEmbeddedMessages(fields)
	if err != nil {
		return nil, err
	}
	fields, err = normalizeSessionTurns(fields)
	if err != nil {
		return nil, err
	}
	fields, err = normalizeTranscriptBlocks(fields)
	if err != nil {
		return nil, err
	}
	return normalizeQueuedMessages(fields)
}
