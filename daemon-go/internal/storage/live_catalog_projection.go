package storage

import (
	"bytes"
	"encoding/json"
)

func sessionStarted(session map[string]json.RawMessage) bool {
	var loaded bool = true
	if raw, exists := session["detail_loaded"]; exists {
		_ = json.Unmarshal(raw, &loaded)
	}
	if !loaded {
		return true
	}
	for _, key := range []string{"turns", "messages"} {
		raw := bytes.TrimSpace(session[key])
		if len(raw) >= 2 && raw[0] == '[' {
			remaining := bytes.TrimLeft(raw[1:], " \t\r\n")
			if len(remaining) > 0 && remaining[0] != ']' {
				return true
			}
		}
	}
	raw, exists := session["provider_cursor"]
	return exists && !bytes.Equal(bytes.TrimSpace(raw), []byte("null"))
}

func sessionListProjection(session map[string]json.RawMessage) map[string]json.RawMessage {
	result := make(map[string]json.RawMessage)
	for _, key := range []string{"id", "metadata_revision", "history_generation", "title", "auto_title", "auto_title_is_prompt", "project_id", "friend_peer_id", "friend_peer_name", "workspace", "side_chat_of", "spawn_group_root", "provider", "antigravity_acp", "model", "pending_model_switch", "runtime_mode", "reasoning_effort", "service_tier", "context_window", "config_activation", "auto_route", "route_decision", "phase", "status", "created_at", "updated_at", "last_reply_at", "archived_at", "pinned_at", "dormant_at", "dormant_exempt_until", "quarantined", "landed_at", "work_activity", "incognito", "agent_rename_allowed", "boss_managed", "planning", "runtime_event_cursor"} {
		if value, exists := session[key]; exists {
			result[key] = append(json.RawMessage(nil), value...)
		}
	}
	var environment string
	_ = json.Unmarshal(session["environment"], &environment)
	var sandboxed bool
	_ = json.Unmarshal(session["sandboxed"], &sandboxed)
	if (environment == "" || environment == "local") && sandboxed {
		environment = "sandbox"
	}
	if environment != "" && environment != "local" {
		result["environment"], _ = json.Marshal(environment)
	}
	result["provider_cursor"] = json.RawMessage("null")
	var incognito bool
	_ = json.Unmarshal(session["incognito"], &incognito)
	if incognito {
		if raw, exists := session["provider_cursor"]; exists {
			result["provider_cursor"] = append(json.RawMessage(nil), raw...)
		}
	}
	result["messages"], result["transcript_blocks"], result["turns"] = json.RawMessage("[]"), json.RawMessage("[]"), json.RawMessage("[]")
	result["detail_loaded"] = json.RawMessage("false")
	return result
}

// SessionListEntry retains the started flag before transcript fields are
// stripped from the list projection.
type SessionListEntry struct {
	Started           bool
	HasQueuedMessages bool `json:"-"`
	Projection        map[string]json.RawMessage
}

// ProjectLiveSession copies only list fields from validated live state.
func ProjectLiveSession(session map[string]json.RawMessage) SessionListEntry {
	queue := bytes.TrimSpace(session["queued_messages"])
	queued := len(queue) > 1 && queue[0] == '[' && !bytes.HasPrefix(bytes.TrimSpace(queue[1:]), []byte("]"))
	return SessionListEntry{Started: sessionStarted(session), HasQueuedMessages: queued, Projection: sessionListProjection(session)}
}
