package storage

import (
	"encoding/json"
	"errors"
	"os"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// PauseStoredAutomation persists the disabled state while preserving the
// schedule, webhook configuration, and run history. The caller serializes
// automation mutations under the data-directory owner.
func PauseStoredAutomation(path, id string, now uint64) error {
	id, err := wireuuid.Normalize(id)
	if err != nil {
		return err
	}
	raw, err := os.ReadFile(path)
	if err != nil {
		return err
	}
	var doc map[string]json.RawMessage
	if err := json.Unmarshal(raw, &doc); err != nil {
		return err
	}
	var definitions []map[string]json.RawMessage
	if err := json.Unmarshal(doc["automations"], &definitions); err != nil {
		return err
	}
	var target map[string]json.RawMessage
	for _, definition := range definitions {
		if jsonString(definition["id"]) != id {
			continue
		}
		if target != nil {
			return errors.New("duplicate automation identity")
		}
		target = definition
	}
	if target == nil {
		return errors.New("unknown automation")
	}
	target["enabled"] = json.RawMessage("false")
	target["nextRunAt"] = json.RawMessage("null")
	target["updatedAt"], _ = json.Marshal(now)
	doc["automations"], err = json.Marshal(definitions)
	if err != nil {
		return err
	}
	updated, err := json.Marshal(doc)
	if err != nil {
		return err
	}
	return writeSettingsAtomic(path, updated)
}
