package storage

import (
	"encoding/json"
	"errors"
	"reflect"
)

type savedQueueItem struct {
	raw       json.RawMessage
	id        string
	owned     bool
	durable   bool
	createdAt uint64
}

func savedQueue(fields sessionFields) ([]savedQueueItem, error) {
	if len(fields["queued_messages"]) == 0 {
		return nil, nil
	}
	var raw []json.RawMessage
	if err := json.Unmarshal(fields["queued_messages"], &raw); err != nil || raw == nil {
		return nil, errors.New("invalid queued messages")
	}
	out := make([]savedQueueItem, 0, len(raw))
	for _, item := range raw {
		value, ok := decodeQueuedMessage(item)
		if !ok {
			return nil, errors.New("invalid queued message")
		}
		id := value["id"].(string)
		_, agent := value["source"]
		durable, _ := value["durable"].(bool)
		normalized, err := json.Marshal(value)
		if err != nil {
			return nil, err
		}
		out = append(out, savedQueueItem{raw: normalized, id: id, owned: agent || durable, durable: durable, createdAt: value["created_at"].(uint64)})
	}
	return out, nil
}

// mergeManagedSessionSave retains daemon-owned transcripts and queue entries.
// The caller applies command-level history, metadata and authority guards first.
func mergeManagedSessionSave(existing, incoming sessionFields) (sessionFields, error) {
	oldUpdated, err := saveUint(existing, "updated_at")
	if err != nil {
		return nil, err
	}
	newUpdated, err := saveUint(incoming, "updated_at")
	if err != nil {
		return nil, err
	}
	oldRev, err := saveUint(existing, "metadata_revision")
	if err != nil {
		return nil, err
	}
	newRev, err := saveUint(incoming, "metadata_revision")
	if err != nil {
		return nil, err
	}
	oldQueue, err := savedQueue(existing)
	if err != nil {
		return nil, err
	}
	newQueue, err := savedQueue(incoming)
	if err != nil {
		return nil, err
	}
	result := cloneSession(existing)
	oldWork, newWork := decodeWorkActivity(string(existing["work_activity"])), decodeWorkActivity(string(incoming["work_activity"]))
	if greaterWorkActivity(newWork, oldWork) {
		copySaveField(result, incoming, "work_activity")
	}
	if newUpdated >= oldUpdated {
		if sessionDetailLoaded(incoming) && newRev >= oldRev && !saveNonNull(incoming["workspace_moved_from"]) {
			oldWorkspace, err := saveMetadataValue(existing, "workspace")
			if err != nil {
				return nil, err
			}
			newWorkspace, err := saveMetadataValue(incoming, "workspace")
			if err != nil {
				return nil, err
			}
			if reflect.DeepEqual(oldWorkspace, newWorkspace) {
				delete(result, "workspace_moved_from")
			}
		}
		for _, key := range []string{"title", "agent_rename_allowed", "project_id", "service_tier", "context_window", "agent_preset", "updated_at", "pinned_at", "dormant_at", "dormant_exempt_until"} {
			copySaveField(result, incoming, key)
		}
		if sessionDetailLoaded(incoming) {
			copySaveField(result, incoming, "runtime_mode")
		}
		if saveNonNull(incoming["last_reply_at"]) {
			copySaveField(result, incoming, "last_reply_at")
		}
		if !saveNonNull(existing["archived_at"]) {
			copySaveField(result, incoming, "archived_at")
		}
		if !saveNonNull(existing["landed_at"]) {
			copySaveField(result, incoming, "landed_at")
		}
		oldAct, newAct := decodeActivation(string(existing["config_activation"])), decodeActivation(string(incoming["config_activation"]))
		if newAct != nil && (oldAct == nil || newAct.Generation > oldAct.Generation || (newAct.Generation == oldAct.Generation && newAct.Revision > oldAct.Revision)) {
			copySaveField(result, incoming, "config_activation")
		}
	}
	if metadataBool(existing, "boss_managed") || metadataBool(incoming, "boss_managed") {
		result["boss_managed"] = json.RawMessage("true")
	} else {
		delete(result, "boss_managed")
	}
	oldPlan, newPlan := decodePlanning(string(existing["planning"])), decodePlanning(string(incoming["planning"]))
	if oldPlan == nil {
		if newPlan != nil {
			copySaveField(result, incoming, "planning")
		}
	} else if newPlan != nil && newPlan.FinalizedAt != nil && (oldPlan.FinalizedAt == nil || *newPlan.FinalizedAt > *oldPlan.FinalizedAt) {
		oldPlan.FinalizedAt = newPlan.FinalizedAt
		result["planning"], _ = json.Marshal(oldPlan)
	}
	incomingIDs := make(map[string]bool, len(newQueue))
	for _, q := range newQueue {
		incomingIDs[q.id] = true
	}
	kept := make([]json.RawMessage, 0, len(oldQueue)+len(newQueue))
	present := make(map[string]bool)
	for _, q := range oldQueue {
		if !sessionDetailLoaded(incoming) || q.owned || incomingIDs[q.id] {
			kept = append(kept, q.raw)
			present[q.id] = true
		}
	}
	for _, q := range newQueue {
		if !q.owned && !present[q.id] {
			kept = append(kept, q.raw)
			present[q.id] = true
		}
	}
	if len(kept) == 0 {
		delete(result, "queued_messages")
	} else {
		result["queued_messages"], _ = json.Marshal(kept)
	}
	if newRev > oldRev {
		setUintField(result, "metadata_revision", newRev)
	} else {
		setUintField(result, "metadata_revision", oldRev)
	}
	config := existing
	if newRev >= oldRev {
		config = incoming
	}
	for _, key := range []string{"provider", "runtime_mode", "model", "reasoning_effort", "service_tier", "context_window", "auto_route", "route_decision"} {
		copySaveField(result, config, key)
	}
	return result, nil
}
