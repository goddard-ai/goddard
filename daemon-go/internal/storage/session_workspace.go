package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"path/filepath"
	"strings"
)

// decodeWorkspace returns a canonical workspace. Legacy worktrees without a
// name use their final path component, as the Rust store does on load.
func decodeWorkspace(raw []byte) (map[string]any, bool) {
	return decodeWorkspaceValue(raw, true)
}

// Wire saves preserve an empty worktree name. Only stored-state loading
// backfills legacy names from the path.
func decodeWorkspaceValue(raw []byte, backfill bool) (map[string]any, bool) {
	tag, err := strictFields(raw, "kind")
	if err != nil {
		return nil, false
	}
	var kind string
	if json.Unmarshal(tag["kind"], &kind) != nil {
		return nil, false
	}
	specs := []fieldSpec{{"kind", "string", false}}
	switch kind {
	case "local":
	case "newWorktree":
		specs = append(specs, fieldSpec{"baseBranch", "string", true})
	case "worktree":
		specs = append(specs, fieldSpec{"path", "string", false}, fieldSpec{"name", "string", true}, fieldSpec{"branch", "string", true}, fieldSpec{"baseBranch", "string", true}, fieldSpec{"adoptedBy", "id", true}, fieldSpec{"borrowed", "bool", true})
	default:
		return nil, false
	}
	names := make([]string, len(specs))
	for i, spec := range specs {
		names[i] = spec.name
	}
	fields, err := strictFields(raw, names...)
	if err != nil {
		return nil, false
	}
	value, ok := decodeObject(filteredJSON(fields), specs...)
	if !ok {
		return nil, false
	}
	if kind == "worktree" {
		for _, key := range []string{"name", "borrowed"} {
			if raw, exists := fields[key]; exists && bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
				return nil, false
			}
		}
		name, _ := value["name"].(string)
		if name == "" && backfill {
			path := value["path"].(string)
			name = filepath.Base(filepath.Clean(path))
			if filepath.Base(strings.TrimRight(path, "/")) == ".." {
				name = ""
			}
			if name == "." || name == ".." || name == string(filepath.Separator) {
				name = ""
			}
		}
		value["name"] = name
		if borrowed, exists := value["borrowed"]; exists && !borrowed.(bool) {
			delete(value, "borrowed")
		}
	}
	return value, true
}

func normalizeDetailIdentity(detail map[string]json.RawMessage) (map[string]json.RawMessage, error) {
	result := make(map[string]json.RawMessage, len(detail))
	for key, value := range detail {
		result[key] = value
	}
	specs := []fieldSpec{{"id", "id", false}, {"project_id", "id", false}, {"title", "string", false}, {"status", "string", false}, {"created_at", "uint", false}, {"updated_at", "uint", false}, {"metadata_revision", "uint", true}, {"history_generation", "uint", true}, {"side_chat_of", "id", true}, {"spawn_group_root", "id", true}, {"last_reply_at", "uint", true}, {"archived_at", "uint", true}, {"pinned_at", "uint", true}, {"dormant_at", "uint", true}, {"dormant_exempt_until", "uint", true}, {"landed_at", "uint", true}, {"friend_peer_id", "string", true}, {"friend_peer_name", "string", true}, {"workspace_moved_from", "string", true}, {"agent_preset", "string", true}, {"provider_session_id", "string", true}, {"incognito", "bool", true}, {"agent_rename_allowed", "bool", true}, {"detail_loaded", "bool", true}, {"phase", "string", true}}
	encoded, _ := json.Marshal(detail)
	values, ok := decodeObject(encoded, specs...)
	if !ok {
		return nil, errors.New("invalid session identity")
	}
	if !oneOf(values["status"].(string), "idle", "connecting", "working", "waiting", "background", "failed") {
		return nil, errors.New("invalid session status")
	}
	if phase, exists := values["phase"]; exists && !oneOf(phase.(string), "planning", "executing") {
		return nil, errors.New("invalid session phase")
	}
	for _, key := range []string{"metadata_revision", "history_generation", "incognito", "agent_rename_allowed", "detail_loaded"} {
		if raw, exists := detail[key]; exists && bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
			return nil, errors.New("invalid " + key)
		}
	}
	for _, spec := range specs {
		value, exists := values[spec.name]
		if !exists {
			delete(result, spec.name)
			continue
		}
		if (spec.name == "metadata_revision" || spec.name == "history_generation") && value.(uint64) == 0 {
			delete(result, spec.name)
			continue
		}
		if (spec.name == "incognito" || spec.name == "agent_rename_allowed") && !value.(bool) {
			delete(result, spec.name)
			continue
		}
		if spec.name == "detail_loaded" && value.(bool) {
			delete(result, spec.name)
			continue
		}
		result[spec.name], _ = json.Marshal(value)
	}
	if raw, exists := detail["workspace"]; exists {
		workspace, ok := decodeWorkspace(raw)
		if !ok {
			return nil, errors.New("invalid workspace")
		}
		if workspace["kind"] == "local" {
			delete(result, "workspace")
		} else {
			result["workspace"], _ = json.Marshal(workspace)
		}
	}
	return result, nil
}
