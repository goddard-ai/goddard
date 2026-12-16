package storage

import (
	"bytes"
	"encoding/json"
	"errors"
)

func saveUint(fields sessionFields, key string) (uint64, error) {
	raw := bytes.TrimSpace(fields[key])
	if len(raw) == 0 {
		return 0, nil
	}
	var value uint64
	if bytes.Equal(raw, []byte("null")) || json.Unmarshal(raw, &value) != nil {
		return 0, errors.New("invalid session " + key)
	}
	return value, nil
}

func saveOptionalUint(fields sessionFields, key string) (*uint64, error) {
	raw := bytes.TrimSpace(fields[key])
	if len(raw) == 0 || bytes.Equal(raw, []byte("null")) {
		return nil, nil
	}
	var value uint64
	if json.Unmarshal(raw, &value) != nil {
		return nil, errors.New("invalid session " + key)
	}
	return &value, nil
}

func copySaveField(dst, src sessionFields, key string) {
	if raw, ok := src[key]; ok {
		dst[key] = append(json.RawMessage(nil), raw...)
	} else {
		delete(dst, key)
	}
}

func saveNonNull(raw json.RawMessage) bool {
	v := bytes.TrimSpace(raw)
	return len(v) != 0 && !bytes.Equal(v, []byte("null"))
}

func greaterWorkActivity(a, b *taskWorkActivity) bool {
	if a == nil {
		return false
	}
	if b == nil {
		return true
	}
	if a.At != b.At {
		return a.At > b.At
	}
	if a.Landed != b.Landed {
		return a.Landed
	}
	rank := func(value *string) int {
		if value == nil {
			return 0
		}
		if *value == "pending" {
			return 1
		}
		return 2
	}
	return rank(a.LandConflict) > rank(b.LandConflict)
}

// mergeSessionListSave applies a validated, pre-reconciled skeleton to an
// existing task without replacing its detail. The caller must first apply the
// save command's history, metadata-revision and managed-session rules.
func mergeSessionListSave(existing, incoming sessionFields, active bool) (sessionFields, bool, error) {
	oldUpdated, err := saveUint(existing, "updated_at")
	if err != nil {
		return nil, false, err
	}
	newUpdated, err := saveUint(incoming, "updated_at")
	if err != nil {
		return nil, false, err
	}
	if newUpdated < oldUpdated {
		return cloneSession(existing), false, nil
	}
	oldRev, err := saveUint(existing, "metadata_revision")
	if err != nil {
		return nil, false, err
	}
	newRev, err := saveUint(incoming, "metadata_revision")
	if err != nil {
		return nil, false, err
	}
	oldReply, err := saveOptionalUint(existing, "last_reply_at")
	if err != nil {
		return nil, false, err
	}
	newReply, err := saveOptionalUint(incoming, "last_reply_at")
	if err != nil {
		return nil, false, err
	}
	result := cloneSession(existing)
	if newRev > oldRev {
		oldRev = newRev
	}
	setUintField(result, "metadata_revision", oldRev)
	for _, key := range []string{"title", "auto_title", "agent_rename_allowed", "project_id", "created_at", "updated_at", "archived_at", "pinned_at", "dormant_at", "dormant_exempt_until", "side_chat_of"} {
		copySaveField(result, incoming, key)
	}
	if !active {
		copySaveField(result, incoming, "status")
	}
	var oldTitle, newTitle *string
	if saveNonNull(existing["auto_title"]) {
		if err := json.Unmarshal(existing["auto_title"], &oldTitle); err != nil {
			return nil, false, err
		}
	}
	if saveNonNull(incoming["auto_title"]) {
		if err := json.Unmarshal(incoming["auto_title"], &newTitle); err != nil {
			return nil, false, err
		}
	}
	sameTitle := (oldTitle == nil && newTitle == nil) || (oldTitle != nil && newTitle != nil && *oldTitle == *newTitle)
	var promptTitle bool
	_ = json.Unmarshal(existing["auto_title_is_prompt"], &promptTitle)
	if promptTitle && sameTitle {
		result["auto_title_is_prompt"] = json.RawMessage("true")
	} else {
		delete(result, "auto_title_is_prompt")
	}
	if newReply != nil && (oldReply == nil || *newReply > *oldReply) {
		copySaveField(result, incoming, "last_reply_at")
	}
	if !saveNonNull(existing["landed_at"]) {
		copySaveField(result, incoming, "landed_at")
	}
	var oldBoss, newBoss bool
	_ = json.Unmarshal(existing["boss_managed"], &oldBoss)
	_ = json.Unmarshal(incoming["boss_managed"], &newBoss)
	if oldBoss || newBoss {
		result["boss_managed"] = json.RawMessage("true")
	} else {
		delete(result, "boss_managed")
	}
	if !saveNonNull(existing["planning"]) {
		copySaveField(result, incoming, "planning")
	}
	oldAct, newAct := decodeActivation(string(existing["config_activation"])), decodeActivation(string(incoming["config_activation"]))
	if newAct != nil && (oldAct == nil || newAct.Generation > oldAct.Generation || (newAct.Generation == oldAct.Generation && newAct.Revision > oldAct.Revision)) {
		copySaveField(result, incoming, "config_activation")
	}
	oldWork, newWork := decodeWorkActivity(string(existing["work_activity"])), decodeWorkActivity(string(incoming["work_activity"]))
	if greaterWorkActivity(newWork, oldWork) {
		copySaveField(result, incoming, "work_activity")
	}
	existingRevision, _ := saveUint(existing, "metadata_revision")
	if newRev >= existingRevision {
		for _, key := range []string{"provider", "runtime_mode", "model", "reasoning_effort", "service_tier", "context_window", "auto_route", "route_decision"} {
			copySaveField(result, incoming, key)
		}
	}
	return result, true, nil
}
