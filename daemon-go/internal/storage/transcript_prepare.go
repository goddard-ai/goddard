package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
)

var transcriptHeaderFields = []string{
	"id", "metadata_revision", "history_generation", "title", "auto_title", "auto_title_is_prompt", "project_id", "workspace", "workspace_moved_from", "friend_peer_id", "friend_peer_name", "workspace_move", "side_chat_of", "spawn_group_root", "provider", "antigravity_acp", "model", "pending_model_switch", "runtime_mode", "environment", "reasoning_effort", "service_tier", "context_window", "config_activation", "agent_preset", "auto_route", "route_decision", "phase", "status", "created_at", "updated_at", "last_reply_at", "archived_at", "pinned_at", "dormant_at", "dormant_exempt_until", "quarantined", "landed_at", "work_activity", "incognito", "agent_rename_allowed", "boss_managed", "planning", "provider_cursor", "suspended_provider_sessions", "pending_provider_context", "available_commands", "thread_goal", "context_usage", "runtime_event_cursor", "details_pruned", "detail_loaded",
}
var headerRequired = map[string]bool{"id": true, "title": true, "project_id": true, "provider": true, "runtime_mode": true, "status": true, "created_at": true, "updated_at": true, "provider_cursor": true}
var headerFalseDefaults = map[string]bool{"auto_title_is_prompt": true, "antigravity_acp": true, "auto_route": true, "quarantined": true, "incognito": true, "agent_rename_allowed": true, "boss_managed": true, "details_pruned": true}
var headerEmptyArrays = map[string]bool{"suspended_provider_sessions": true, "available_commands": true}

// transcriptHeader emits the field order and outer omission rules used by the
// Rust AgentSession serializer. The caller supplies validated, normalized
// nested values; their canonical Rust serialization is still being ported.
func transcriptHeader(session map[string]json.RawMessage) (string, error) {
	values := map[string]any{}
	for _, key := range transcriptHeaderFields {
		raw, exists := session[key]
		if !exists {
			if key == "provider_cursor" {
				values[key] = nil
			} else if headerRequired[key] {
				return "", fmt.Errorf("missing session field %s", key)
			}
			continue
		}
		trimmed := bytes.TrimSpace(raw)
		if !json.Valid(trimmed) {
			return "", fmt.Errorf("invalid session field %s", key)
		}
		if bytes.Equal(trimmed, []byte("null")) && !headerRequired[key] {
			continue
		}
		if headerFalseDefaults[key] && bytes.Equal(trimmed, []byte("false")) {
			continue
		}
		if headerEmptyArrays[key] && bytes.Equal(trimmed, []byte("[]")) {
			continue
		}
		if (key == "metadata_revision" || key == "history_generation") && bytes.Equal(trimmed, []byte("0")) {
			continue
		}
		if key == "detail_loaded" && bytes.Equal(trimmed, []byte("true")) {
			continue
		}
		if key == "environment" && bytes.Equal(trimmed, []byte(`"local"`)) {
			continue
		}
		if key == "workspace" {
			var v struct {
				Kind string `json:"kind"`
			}
			if json.Unmarshal(trimmed, &v) == nil && v.Kind == "local" {
				continue
			}
		}
		values[key] = json.RawMessage(bytes.Clone(trimmed))
	}
	return orderedObject(values, transcriptHeaderFields...)
}

func transcriptTurn(raw json.RawMessage) (TranscriptIndexTurn, error) {
	value, ok := decodeSessionTurn(raw)
	if !ok {
		return TranscriptIndexTurn{}, errors.New("invalid session turn")
	}
	if checkpoint, ok := value["checkpoint"].(map[string]any); ok {
		files := checkpoint["files"].([]map[string]any)
		encoded := make([]json.RawMessage, 0, len(files))
		for _, file := range files {
			s, err := orderedObject(file, "path", "additions", "deletions")
			if err != nil {
				return TranscriptIndexTurn{}, err
			}
			encoded = append(encoded, json.RawMessage(s))
		}
		checkpoint["files"] = encoded
		s, err := orderedObject(checkpoint, "turn_count", "git_ref", "status", "files", "additions", "deletions", "created_at")
		if err != nil {
			return TranscriptIndexTurn{}, err
		}
		value["checkpoint"] = json.RawMessage(s)
	}
	data, err := orderedObject(value, "id", "turn_count", "status", "provider_turn_started", "provider_started_at", "provider_resume_at", "interruption", "started_at", "completed_at", "checkpoint")
	if err != nil {
		return TranscriptIndexTurn{}, err
	}
	return TranscriptIndexTurn{ID: value["id"].(string), Count: value["turn_count"].(uint64), Data: data}, nil
}

func orderedObjectArray(values []map[string]any, fields ...string) ([]json.RawMessage, error) {
	out := make([]json.RawMessage, 0, len(values))
	for _, item := range values {
		s, err := orderedObject(item, fields...)
		if err != nil {
			return nil, err
		}
		out = append(out, json.RawMessage(s))
	}
	return out, nil
}

func serializeQueued(raw json.RawMessage) (string, error) {
	value, ok := decodeQueuedMessage(raw)
	if !ok {
		return "", errors.New("invalid queued message")
	}
	if configuration, ok := value["configuration"].(map[string]any); ok {
		options := configuration["options"].(map[string]any)
		encoded, err := orderedObject(options, "mode", "model", "reasoningEffort", "serviceTier", "contextWindow")
		if err != nil {
			return "", err
		}
		configuration["options"] = json.RawMessage(encoded)
		encoded, err = orderedObject(configuration, "provider", "options")
		if err != nil {
			return "", err
		}
		value["configuration"] = json.RawMessage(encoded)
	}
	for _, spec := range []struct {
		key    string
		fields []string
	}{{"attachments", []string{"path", "mention", "name", "is_dir", "is_image", "blob_reference", "pasted_text_preview", "session_id"}}, {"atoms", []string{"label", "payload", "session_id"}}, {"outcome_reminder", []string{"task_id", "unattended_since", "last_activity_at"}}} {
		if items, ok := value[spec.key].([]map[string]any); ok {
			encoded, err := orderedObjectArray(items, spec.fields...)
			if err != nil {
				return "", err
			}
			value[spec.key] = encoded
		}
	}
	if report, ok := value["report_trigger"].(map[string]any); ok {
		encoded, err := serdeText(report)
		if err != nil {
			return "", err
		}
		encoded, err = serializeMessageMetadata(json.RawMessage(encoded), "report")
		if err != nil {
			return "", err
		}
		value["report_trigger"] = json.RawMessage(encoded)
	}
	if source, ok := value["source"].(map[string]any); ok {
		agent := source["agent"].(map[string]any)
		encoded, err := orderedObject(agent, "sentBy")
		if err != nil {
			return "", err
		}
		value["source"] = map[string]any{"agent": json.RawMessage(encoded)}
	}
	return orderedObject(value, "id", "content", "configuration", "display_content", "attachments", "atoms", "hidden", "report_trigger", "outcome_reminder", "source", "durable", "created_at")
}

// PrepareSessionTranscriptIndex builds an index batch from a validated,
// normalized hydrated session. Nested header and queued-message serialization
// must already match Rust's model serialization. The caller must fence stale
// saves and commit this batch with its canonical detail and message rows.
func PrepareSessionTranscriptIndex(session map[string]json.RawMessage) (*TranscriptIndexBatch, error) {
	if !sessionDetailLoaded(session) {
		return nil, errors.New("cannot index an unhydrated session")
	}
	return prepareStoredTranscriptIndex(session)
}

// The conversion path already loaded canonical detail and messages from disk;
// a persisted legacy detail_loaded=false is retained in its header.
func prepareStoredTranscriptIndex(session map[string]json.RawMessage) (*TranscriptIndexBatch, error) {
	id, err := sessionID(session)
	if err != nil {
		return nil, err
	}
	entries, err := FlattenTranscript(session)
	if err != nil {
		return nil, err
	}
	header, err := transcriptHeader(session)
	if err != nil {
		return nil, err
	}
	var messages []json.RawMessage
	if raw, ok := session["messages"]; ok {
		if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &messages) != nil {
			return nil, errors.New("invalid session messages")
		}
	}
	var turns []json.RawMessage
	if raw, ok := session["turns"]; ok {
		if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &turns) != nil {
			return nil, errors.New("invalid session turns")
		}
	}
	encodedTurns := make([]TranscriptIndexTurn, 0, len(turns))
	for _, raw := range turns {
		turn, e := transcriptTurn(raw)
		if e != nil {
			return nil, e
		}
		encodedTurns = append(encodedTurns, turn)
	}
	queued := "[]"
	if raw, ok := session["queued_messages"]; ok {
		var list []json.RawMessage
		if bytes.Equal(bytes.TrimSpace(raw), []byte("null")) || json.Unmarshal(raw, &list) != nil {
			return nil, errors.New("invalid queued messages")
		}
		encoded := make([]json.RawMessage, 0, len(list))
		for _, item := range list {
			value, e := serializeQueued(item)
			if e != nil {
				return nil, e
			}
			encoded = append(encoded, json.RawMessage(value))
		}
		queued, err = serdeText(encoded)
		if err != nil {
			return nil, err
		}
	}
	var pruned bool
	if raw, ok := session["details_pruned"]; ok {
		if json.Unmarshal(raw, &pruned) != nil {
			return nil, errors.New("invalid details pruned flag")
		}
	}
	return PrepareTranscriptIndex(TranscriptIndexInput{SessionID: id, Entries: entries, Turns: encodedTurns, MessageCount: uint32(len(messages)), QueuedMessages: queued, SessionHeader: header, DetailsPruned: pruned})
}
