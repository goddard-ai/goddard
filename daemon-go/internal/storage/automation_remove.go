package storage

import (
	"encoding/json"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// RemoveStoredAutomation removes the definition and its run history in one
// atomic document write. Task transcripts and workspaces are independent.
func RemoveStoredAutomation(path, id string, publish func(json.RawMessage)) error {
	id, err := wireuuid.Normalize(id)
	if err != nil {
		return err
	}
	return updateAutomationRuns(path, publish, func(doc map[string]json.RawMessage, runs []json.RawMessage) ([]json.RawMessage, error) {
		var definitions []json.RawMessage
		if err := json.Unmarshal(doc["automations"], &definitions); err != nil {
			return nil, err
		}
		remaining := make([]json.RawMessage, 0, len(definitions))
		for _, raw := range definitions {
			var definition struct{ ID string }
			if err := json.Unmarshal(raw, &definition); err != nil {
				return nil, err
			}
			if definition.ID != id {
				remaining = append(remaining, raw)
			}
		}
		if len(remaining) == len(definitions) {
			return nil, ErrUnknownAutomation
		}
		kept := make([]json.RawMessage, 0, len(runs))
		for _, raw := range runs {
			var run struct{ AutomationID string }
			if err := json.Unmarshal(raw, &run); err != nil {
				return nil, err
			}
			if run.AutomationID != id {
				kept = append(kept, raw)
			}
		}
		var err error
		doc["automations"], err = json.Marshal(remaining)
		return kept, err
	})
}
