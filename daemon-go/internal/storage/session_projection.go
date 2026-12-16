package storage

import (
	"encoding/json"
	"errors"
	"path/filepath"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ProjectSession produces a list-only AgentSession JSON object. Fields whose
// optional metadata is decoded and normalized where possible.
func ProjectSession(row SessionColumns) (map[string]any, error) {
	provider, ok := canonicalProvider(row.Provider)
	if !ok {
		return nil, errors.New("unknown provider")
	}
	switch row.Status {
	case "idle", "connecting", "working", "waiting", "background", "failed":
	default:
		return nil, errors.New("unknown session status")
	}

	result := map[string]any{"id": row.ID, "project_id": row.ProjectID, "title": row.Title, "provider": provider, "status": row.Status, "created_at": row.CreatedAt, "updated_at": row.UpdatedAt, "runtime_mode": "autoAcceptEdits", "provider_cursor": nil, "messages": []any{}, "transcript_blocks": []any{}, "turns": []any{}, "detail_loaded": false}
	if row.MetadataRevision != 0 {
		result["metadata_revision"] = row.MetadataRevision
	}
	if row.HistoryGeneration != 0 {
		result["history_generation"] = row.HistoryGeneration
	}
	for name, value := range map[string]*string{"auto_title": row.AutoTitle, "model": row.Model, "friend_peer_id": row.FriendPeerID, "friend_peer_name": row.FriendPeerName, "reasoning_effort": row.ReasoningEffort} {
		if value != nil {
			result[name] = *value
		}
	}
	for name, value := range map[string]*uint64{"last_reply_at": row.LastReplyAt, "archived_at": row.ArchivedAt, "pinned_at": row.PinnedAt, "dormant_at": row.DormantAt, "dormant_exempt_until": row.DormantExemptUntil, "landed_at": row.LandedAt} {
		if value != nil {
			result[name] = *value
		}
	}
	if row.AgentRenameAllowed {
		result["agent_rename_allowed"] = true
	}
	if row.BossManaged {
		result["boss_managed"] = true
	}
	for name, value := range map[string]*string{"side_chat_of": row.SideChatOf, "spawn_group_root": row.SpawnGroupRoot} {
		if value != nil {
			if id, err := wireuuid.Normalize(*value); err == nil {
				result[name] = id
			}
		}
	}
	if row.Workspace != nil {
		workspace, err := projectWorkspace(*row.Workspace)
		if err != nil {
			return nil, err
		}
		if workspace != nil {
			result["workspace"] = workspace
		}
	}
	if row.Planning != nil {
		if value := decodePlanning(*row.Planning); value != nil {
			result["planning"] = value
		}
	}
	if row.RuntimeEventCursor != nil {
		if value := decodeRuntimeCursor(*row.RuntimeEventCursor); value != nil {
			result["runtime_event_cursor"] = value
		}
	}
	if row.ConfigActivation != nil {
		if value := decodeActivation(*row.ConfigActivation); value != nil {
			result["config_activation"] = value
		}
	}
	if row.WorkActivity != nil {
		if value := decodeWorkActivity(*row.WorkActivity); value != nil {
			result["work_activity"] = value
		}
	}
	if row.TaskConfiguration != nil {
		if err := applyTaskConfiguration(result, *row.TaskConfiguration); err != nil {
			return nil, err
		}
	}
	return result, nil
}
func canonicalProvider(value string) (string, bool) {
	switch value {
	case "antigravity", "amp", "claude", "codex", "copilot", "cursor", "deepSeek", "devin", "droid", "fx", "openCode", "goose", "grok", "kimi", "muse", "ohMyPi", "pi":
		return value, true
	case "openCode2":
		return "openCode", true
	default:
		return "", false
	}
}
func projectWorkspace(value string) (map[string]any, error) {
	var fields map[string]json.RawMessage
	if json.Unmarshal([]byte(value), &fields) != nil || fields == nil {
		return nil, nil
	}
	var kind string
	if json.Unmarshal(fields["kind"], &kind) != nil {
		return nil, nil
	}
	switch kind {
	case "local":
		return nil, nil
	case "newWorktree":
		result := map[string]any{"kind": kind}
		if raw, ok := fields["baseBranch"]; ok && string(raw) != "null" {
			var branch string
			if json.Unmarshal(raw, &branch) != nil {
				return nil, nil
			}
			result["baseBranch"] = branch
		}
		return result, nil
	case "worktree":
		var path string
		if string(fields["path"]) == "null" || json.Unmarshal(fields["path"], &path) != nil {
			return nil, nil
		}
		result := map[string]any{"kind": kind, "path": path}
		var name string
		if raw, ok := fields["name"]; ok {
			if string(raw) == "null" || json.Unmarshal(raw, &name) != nil {
				return nil, nil
			}
		}
		if name == "" {
			name = filepath.Base(filepath.Clean(path))
			if name == "." || name == string(filepath.Separator) {
				name = ""
			}
		}
		result["name"] = name
		for _, key := range []string{"branch", "baseBranch", "adoptedBy"} {
			if raw, ok := fields[key]; ok && string(raw) != "null" {
				var str string
				if json.Unmarshal(raw, &str) != nil {
					return nil, nil
				}
				if key == "adoptedBy" {
					var err error
					str, err = wireuuid.Normalize(str)
					if err != nil {
						return nil, nil
					}
				}
				result[key] = str
			}
		}
		if raw, ok := fields["borrowed"]; ok {
			var b bool
			if string(raw) == "null" || json.Unmarshal(raw, &b) != nil {
				return nil, nil
			}
			if b {
				result["borrowed"] = true
			}
		}
		return result, nil
	default:
		return nil, nil
	}
}
