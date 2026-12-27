package storage

import (
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type sessionSaveContext struct {
	activeRuntime                                  *string
	taskViews, stable, managed, employee, bossChat bool
}

func sessionSavePrecedes(existing, incoming sessionFields, active *string) (bool, error) {
	old := decodeRuntimeCursor(string(existing["runtime_event_cursor"]))
	next := decodeRuntimeCursor(string(incoming["runtime_event_cursor"]))
	if active != nil {
		id, err := wireuuid.Normalize(*active)
		if err != nil {
			return false, err
		}
		oldActive, newActive := old != nil && old.RuntimeID == id, next != nil && next.RuntimeID == id
		if oldActive != newActive {
			return oldActive, nil
		}
	}
	if old != nil && next != nil && old.RuntimeID == next.RuntimeID && old.Epoch == next.Epoch {
		return next.Sequence < old.Sequence, nil
	}
	if old != nil && next == nil && oneOf(metadataString(existing, "status"), "connecting", "working", "waiting", "background") {
		return true, nil
	}
	oldTime, err := saveUint(existing, "updated_at")
	if err != nil {
		return false, err
	}
	newTime, err := saveUint(incoming, "updated_at")
	if err != nil {
		return false, err
	}
	return newTime < oldTime, nil
}

// honorSavedPruning preserves an archive's payload-prune decision against a
// stale client, while unarchiving permits future transcript payloads again.
func honorSavedPruning(existing, incoming sessionFields) (sessionFields, error) {
	result := cloneSession(incoming)
	if !saveNonNull(result["archived_at"]) {
		delete(result, "details_pruned")
		return result, nil
	}
	if !metadataBool(existing, "details_pruned") && !metadataBool(result, "details_pruned") {
		return result, nil
	}
	blocks, err := savedObjects(result, "transcript_blocks")
	if err != nil {
		return nil, err
	}
	for _, block := range blocks {
		normalized, ok := decodeTranscriptBlock(mustMarshalSave(block))
		if !ok {
			return nil, errors.New("invalid transcript block")
		}
		content := normalized["content"].(map[string]any)
		activities := content["data"].([]map[string]any)
		for _, activity := range activities {
			activity["detail"] = nil
			for _, key := range []string{"arguments", "output", "output_truncated", "image_urls", "reasoning"} {
				delete(activity, key)
			}
			if changes, ok := activity["file_changes"].([]map[string]any); ok {
				for _, change := range changes {
					delete(change, "diff")
				}
			}
		}
		encoded, err := json.Marshal(normalized)
		if err != nil {
			return nil, err
		}
		var replacement sessionFields
		if err := json.Unmarshal(encoded, &replacement); err != nil {
			return nil, err
		}
		for key := range block {
			delete(block, key)
		}
		for key, value := range replacement {
			block[key] = value
		}
	}
	result["transcript_blocks"], _ = json.Marshal(blocks)
	result["details_pruned"] = json.RawMessage("true")
	return result, nil
}

func mustMarshalSave(fields sessionFields) []byte { encoded, _ := json.Marshal(fields); return encoded }

// mergeExistingSessionSave composes the Rust daemon's per-session save
// decisions. Both inputs must be validated; the caller owns locks, hydration,
// removal fencing, archive cascades, persistence and cross-service cleanup.
func mergeExistingSessionSave(existing, incoming sessionFields, context sessionSaveContext) (sessionFields, bool, error) {
	return mergeExistingSessionSaveWithHydration(existing, incoming, context, nil)
}

// hydrate is called only where the Rust save explicitly hydrates the resident
// row, after tail verification and metadata reconciliation.
func mergeExistingSessionSaveWithHydration(existing, incoming sessionFields, context sessionSaveContext, hydrate func(sessionFields) (sessionFields, error)) (sessionFields, bool, error) {
	ensureDetail := func() error {
		if sessionDetailLoaded(existing) {
			return nil
		}
		if hydrate == nil {
			return errors.New("full save requires hydrated session")
		}
		var err error
		existing, err = hydrate(existing)
		if err != nil {
			return err
		}
		if existing == nil || !sessionDetailLoaded(existing) {
			return errors.New("session hydration did not load detail")
		}
		return nil
	}
	candidate := cloneSession(incoming)
	if context.bossChat && !context.employee && metadataBool(existing, "boss_managed") {
		copySaveField(candidate, existing, "archived_at")
	}
	candidate, accepted, err := reconcileSessionSaveMetadata(existing, candidate)
	if err != nil || !accepted {
		return candidate, accepted, err
	}
	if context.employee {
		for _, key := range []string{"provider", "model", "reasoning_effort"} {
			copySaveField(candidate, existing, key)
		}
	}
	if sessionDetailLoaded(candidate) && metadataString(candidate, "provider") == metadataString(existing, "provider") && (saveNonNull(candidate["pending_provider_context"]) || saveNonNull(existing["pending_provider_context"])) && !metadataBool(existing, "boss_managed") {
		switched, err := latestSavedProviderSwitch(existing)
		if err != nil {
			return nil, false, err
		}
		if switched != nil && switched.Provider == metadataString(existing, "provider") {
			copySaveField(candidate, existing, "pending_provider_context")
		}
	}
	if context.taskViews && sessionDetailLoaded(candidate) && !metadataBool(existing, "boss_managed") && !context.employee && !context.stable {
		if err := ensureDetail(); err != nil {
			return nil, false, err
		}
		candidate, err = preserveTaskViewSave(existing, candidate)
		if err != nil {
			return nil, false, err
		}
	}
	if context.employee || metadataBool(existing, "boss_managed") || context.managed || context.stable {
		merged, err := mergeManagedSessionSave(existing, candidate)
		if err != nil {
			return nil, false, err
		}
		if context.stable && !context.employee && !metadataBool(existing, "boss_managed") && !context.managed {
			oldTime, err := saveUint(existing, "updated_at")
			if err != nil {
				return nil, false, err
			}
			newTime, err := saveUint(candidate, "updated_at")
			if err != nil {
				return nil, false, err
			}
			if newTime >= oldTime {
				copySaveField(merged, candidate, "archived_at")
			}
		}
		return merged, true, nil
	}
	if !sessionDetailLoaded(candidate) {
		return mergeSessionListSave(existing, candidate, context.activeRuntime != nil)
	}
	if sessionStarted(existing) && !sessionStarted(candidate) {
		return cloneSession(existing), false, nil
	}
	stale, err := sessionSavePrecedes(existing, candidate, context.activeRuntime)
	if err != nil {
		return nil, false, err
	}
	if stale {
		merged, err := mergeManagedSessionSave(existing, candidate)
		return merged, err == nil, err
	}
	if err := ensureDetail(); err != nil {
		return nil, false, err
	}
	encoded, err := json.Marshal(existing)
	if err != nil {
		return nil, false, err
	}
	candidate, err = preserveTerminalCheckpoints(candidate, string(encoded))
	if err != nil {
		return nil, false, err
	}
	candidate, err = preserveDaemonQueueFull(existing, candidate)
	if err != nil {
		return nil, false, err
	}
	if err := preserveSettledLandingReceipts(existing, candidate); err != nil {
		return nil, false, err
	}
	candidate, err = honorSavedPruning(existing, candidate)
	if err != nil {
		return nil, false, err
	}
	oldAct, newAct := decodeActivation(string(existing["config_activation"])), decodeActivation(string(candidate["config_activation"]))
	if oldAct != nil && (newAct == nil || oldAct.Generation > newAct.Generation || (oldAct.Generation == newAct.Generation && oldAct.Revision > newAct.Revision)) {
		copySaveField(candidate, existing, "config_activation")
	}
	// Trust clears quarantine only. A received file stays sandboxed even
	// if a stale desktop save omits the environment.
	if metadataString(existing, "friend_peer_id") != "" && metadataString(existing, "environment") == "sandbox" {
		copySaveField(candidate, existing, "environment")
		copySaveField(candidate, existing, "friend_peer_id")
		copySaveField(candidate, existing, "friend_peer_name")
	}
	copySaveField(candidate, existing, "spawn_group_root")
	return candidate, true, nil
}
