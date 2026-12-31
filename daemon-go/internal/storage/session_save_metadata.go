package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"math"
	"reflect"
)

var savedMetadataFields = []string{"provider", "runtime_mode", "model", "reasoning_effort", "service_tier", "context_window", "auto_route", "route_decision", "workspace", "title", "auto_title", "auto_title_is_prompt", "agent_rename_allowed", "archived_at", "pinned_at", "dormant_at", "dormant_exempt_until"}

// saveMetadataValue compares decoded serde values rather than JSON spelling;
// absent optional fields and explicit null represent the same value.
func saveMetadataValue(fields sessionFields, key string) (any, error) {
	raw := bytes.TrimSpace(fields[key])
	if len(raw) == 0 || bytes.Equal(raw, []byte("null")) {
		switch key {
		case "auto_route", "auto_title_is_prompt", "agent_rename_allowed":
			return false, nil
		case "workspace":
			return map[string]any{"kind": "local"}, nil
		default:
			return nil, nil
		}
	}
	decoder := json.NewDecoder(bytes.NewReader(raw))
	decoder.UseNumber()
	var value any
	if err := decoder.Decode(&value); err != nil {
		return nil, err
	}
	if key == "route_decision" {
		decision, ok := decodeRouteDecision(raw)
		if !ok {
			return nil, errors.New("invalid route decision")
		}
		return decision, nil
	}
	if key == "provider" {
		provider, ok := value.(string)
		if !ok {
			return nil, errors.New("invalid provider")
		}
		provider, ok = canonicalProvider(provider)
		if !ok {
			return nil, errors.New("invalid provider")
		}
		return provider, nil
	}
	if key == "runtime_mode" && value == "plan" {
		return "ask", nil
	}
	if key == "workspace" {
		workspace, ok := value.(map[string]any)
		if !ok {
			return nil, errors.New("invalid workspace")
		}
		switch workspace["kind"] {
		case "local":
			return map[string]any{"kind": "local"}, nil
		case "newWorktree":
			return map[string]any{"kind": "newWorktree", "baseBranch": workspace["baseBranch"]}, nil
		case "worktree":
			name, _ := workspace["name"].(string)
			borrowed, _ := workspace["borrowed"].(bool)
			path, ok := workspace["path"].(string)
			if !ok {
				return nil, errors.New("invalid workspace path")
			}
			return map[string]any{"kind": "worktree", "path": metadataPathComponents(path), "name": name, "branch": workspace["branch"], "baseBranch": workspace["baseBranch"], "adoptedBy": workspace["adoptedBy"], "borrowed": borrowed}, nil
		default:
			return nil, errors.New("invalid workspace kind")
		}
	}
	return value, nil
}

func saveMetadataEqual(a, b sessionFields) (bool, error) {
	for _, key := range savedMetadataFields {
		left, err := saveMetadataValue(a, key)
		if err != nil {
			return false, err
		}
		right, err := saveMetadataValue(b, key)
		if err != nil {
			return false, err
		}
		if !reflect.DeepEqual(left, right) {
			return false, nil
		}
	}
	return true, nil
}

type savedProviderSwitch struct{ ID, Provider, Source string }

func latestSavedProviderSwitch(session sessionFields) (*savedProviderSwitch, error) {
	raw := session["messages"]
	if len(raw) == 0 {
		return nil, nil
	}
	var messages []struct {
		ID     string `json:"id"`
		Notice *struct {
			Type string `json:"type"`
			To   string `json:"to"`
			From string `json:"from"`
		} `json:"notice"`
	}
	if err := json.Unmarshal(raw, &messages); err != nil {
		return nil, err
	}
	for i := len(messages) - 1; i >= 0; i-- {
		message := messages[i]
		if message.Notice != nil && message.Notice.Type == "providerSwitched" {
			return &savedProviderSwitch{message.ID, message.Notice.To, message.Notice.From}, nil
		}
	}
	return nil, nil
}

// reconcileSessionSaveMetadata handles the history and metadata guards before
// the caller chooses a list, managed or full-detail merge. Both inputs must have
// passed the daemon's AgentSession wire validation.
func reconcileSessionSaveMetadata(existing, incoming sessionFields) (sessionFields, bool, error) {
	result := cloneSession(incoming)
	existingGeneration, err := saveUint(existing, "history_generation")
	if err != nil {
		return nil, false, err
	}
	incomingGeneration, err := saveUint(result, "history_generation")
	if err != nil {
		return nil, false, err
	}
	if sessionDetailLoaded(result) && incomingGeneration != existingGeneration {
		result = cloneSession(existing)
	}
	oldWork, newWork := decodeWorkActivity(string(existing["work_activity"])), decodeWorkActivity(string(result["work_activity"]))
	if greaterWorkActivity(oldWork, newWork) {
		copySaveField(result, existing, "work_activity")
	}
	if saveNonNull(existing["landed_at"]) {
		copySaveField(result, existing, "landed_at")
	}
	oldRev, err := saveUint(existing, "metadata_revision")
	if err != nil {
		return nil, false, err
	}
	newRev, err := saveUint(result, "metadata_revision")
	if err != nil {
		return nil, false, err
	}
	if newRev < oldRev {
		oldProvider, err := saveMetadataValue(existing, "provider")
		if err != nil {
			return nil, false, err
		}
		newProvider, err := saveMetadataValue(result, "provider")
		if err != nil {
			return nil, false, err
		}
		if oldProvider != newProvider {
			return result, false, nil
		}
		if sessionDetailLoaded(result) {
			previous, err := latestSavedProviderSwitch(existing)
			if err != nil {
				return nil, false, err
			}
			current, err := latestSavedProviderSwitch(result)
			if err != nil {
				return nil, false, err
			}
			if previous != nil && !reflect.DeepEqual(previous, current) {
				return result, false, nil
			}
		}
		oldWorkspace, err := saveMetadataValue(existing, "workspace")
		if err != nil {
			return nil, false, err
		}
		newWorkspace, err := saveMetadataValue(result, "workspace")
		if err != nil {
			return nil, false, err
		}
		oldKind := oldWorkspace.(map[string]any)["kind"]
		newKind := newWorkspace.(map[string]any)["kind"]
		assigned := oldKind == "newWorktree" && newKind == "worktree"
		var assignedWorkspace json.RawMessage
		if assigned {
			assignedWorkspace = append(json.RawMessage(nil), result["workspace"]...)
		}
		if !reflect.DeepEqual(oldWorkspace, newWorkspace) {
			copySaveField(result, existing, "workspace_moved_from")
			copySaveField(result, existing, "workspace_move")
		}
		for _, key := range savedMetadataFields {
			copySaveField(result, existing, key)
		}
		if assigned {
			result["workspace"] = assignedWorkspace
		}
		setUintField(result, "metadata_revision", oldRev)
		dormant, err := saveOptionalUint(existing, "dormant_at")
		if err != nil {
			return nil, false, err
		}
		updated, err := saveUint(existing, "updated_at")
		if err != nil {
			return nil, false, err
		}
		if dormant != nil && *dormant >= updated {
			copySaveField(result, existing, "updated_at")
		}
	} else {
		equal, err := saveMetadataEqual(existing, result)
		if err != nil {
			return nil, false, err
		}
		revision := oldRev
		if !equal {
			if revision >= math.MaxInt64 {
				return nil, false, errors.New("task metadata revision exhausted")
			}
			revision++
		}
		if revision > math.MaxInt64 {
			return nil, false, errors.New("task metadata revision exhausted")
		}
		setUintField(result, "metadata_revision", revision)
	}
	return result, true, nil
}
