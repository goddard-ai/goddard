package storage

import (
	"encoding/json"
	"errors"
	"os"
	"sync"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

var automationDocumentWrite sync.Mutex

// SetStoredAutomationEnabled persists pause or resume while preserving the
// schedule, webhook configuration, and run history. The daemon must own
// the data directory when applying the change.
func SetStoredAutomationEnabled(path, id string, enabled bool, now time.Time, publish func(json.RawMessage)) error {
	automationDocumentWrite.Lock()
	defer automationDocumentWrite.Unlock()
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
	var next *int64
	if enabled {
		if saveNonNull(target["schedule"]) {
			occurrence, err := nextAutomationRun(target["schedule"], jsonString(target["timezone"]), now)
			if err != nil {
				return err
			}
			stamp := occurrence.Unix()
			next = &stamp
		} else if jsonString(target["webhookSecret"]) == "" {
			return errors.New("enabled automation requires a schedule or webhook")
		}
	}
	target["enabled"], _ = json.Marshal(enabled)
	target["nextRunAt"], _ = json.Marshal(next)
	target["updatedAt"], _ = json.Marshal(now.Unix())
	doc["automations"], err = json.Marshal(definitions)
	if err != nil {
		return err
	}
	updated, err := json.Marshal(doc)
	if err != nil {
		return err
	}
	if err := writeSettingsAtomic(path, updated); err != nil {
		return err
	}
	if publish != nil {
		publish(updated)
	}
	return nil
}
