package storage

import (
	"encoding/json"
	"errors"
	"os"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type StoredAutomationRun struct {
	ID           string `json:"id"`
	AutomationID string `json:"automationId"`
	Trigger      string `json:"trigger"`
	Status       string `json:"status"`
	ScheduledFor int64  `json:"scheduledFor"`
	CreatedAt    int64  `json:"createdAt"`
	UpdatedAt    int64  `json:"updatedAt"`
	SessionID    string `json:"sessionId,omitempty"`
	MessageID    string `json:"messageId,omitempty"`
	TurnID       string `json:"turnId,omitempty"`
	StartedAt    *int64 `json:"startedAt,omitempty"`
	FinishedAt   *int64 `json:"finishedAt,omitempty"`
	Error        string `json:"error,omitempty"`
}

type ExistingAutomationRun struct {
	StoredAutomationRun
	Provider, Model, Prompt string
}

// AcceptExistingAutomationRun records a manual attempt and binds its
// transcript identities before the provider can observe the prompt.
func AcceptExistingAutomationRun(path, automationID, runID, messageID, turnID string, now time.Time, publish func(json.RawMessage)) (ExistingAutomationRun, error) {
	var result ExistingAutomationRun
	id, err := wireuuid.Normalize(automationID)
	if err != nil {
		return result, err
	}
	err = updateAutomationRuns(path, publish, func(doc map[string]json.RawMessage, runs []json.RawMessage) ([]json.RawMessage, error) {
		var definitions []struct {
			ID, Workspace, SessionID, Provider, Model, Prompt string
			Enabled                                           bool
			Precheck                                          json.RawMessage
		}
		if err := json.Unmarshal(doc["automations"], &definitions); err != nil {
			return nil, err
		}
		for _, definition := range definitions {
			if definition.ID != id {
				continue
			}
			if !definition.Enabled || definition.Workspace != "existing" || saveNonNull(definition.Precheck) {
				return nil, errors.New("manual runs require an enabled existing-task automation without a precheck")
			}
			task, err := wireuuid.Normalize(definition.SessionID)
			if err != nil {
				return nil, err
			}
			now := now.Unix()
			result = ExistingAutomationRun{
				StoredAutomationRun: StoredAutomationRun{ID: runID, AutomationID: id, Trigger: "manual", Status: "pending",
					ScheduledFor: now, CreatedAt: now, UpdatedAt: now, SessionID: task, MessageID: messageID, TurnID: turnID},
				Provider: definition.Provider, Model: definition.Model, Prompt: definition.Prompt,
			}
			entry, err := json.Marshal(result.StoredAutomationRun)
			if err != nil {
				return nil, err
			}
			return append([]json.RawMessage{entry}, runs...), nil
		}
		return nil, errors.New("unknown automation")
	})
	return result, err
}

func UpdateStoredAutomationRun(path string, run StoredAutomationRun, publish func(json.RawMessage)) error {
	return updateAutomationRuns(path, publish, func(_ map[string]json.RawMessage, rows []json.RawMessage) ([]json.RawMessage, error) {
		for i, raw := range rows {
			var existing StoredAutomationRun
			if err := json.Unmarshal(raw, &existing); err != nil {
				return nil, err
			}
			if existing.ID != run.ID {
				continue
			}
			if existing.Status != "pending" && existing.Status != "running" {
				return rows, nil
			}
			var err error
			rows[i], err = json.Marshal(run)
			return rows, err
		}
		return nil, errors.New("automation run is unavailable")
	})
}

func updateAutomationRuns(path string, publish func(json.RawMessage), change func(map[string]json.RawMessage, []json.RawMessage) ([]json.RawMessage, error)) error {
	automationDocumentWrite.Lock()
	defer automationDocumentWrite.Unlock()
	raw, err := os.ReadFile(path)
	if err != nil {
		return err
	}
	doc := map[string]json.RawMessage{"runs": json.RawMessage("[]")}
	if err := json.Unmarshal(raw, &doc); err != nil || doc == nil {
		return errors.New("invalid stored automation document")
	}
	var runs []json.RawMessage
	if err := json.Unmarshal(doc["runs"], &runs); err != nil {
		return err
	}
	runs, err = change(doc, runs)
	if err != nil {
		return err
	}
	doc["runs"], err = json.Marshal(runs)
	if err != nil {
		return err
	}
	encoded, err := json.Marshal(doc)
	if err != nil {
		return err
	}
	if err := writeSettingsAtomic(path, encoded); err != nil {
		return err
	}
	if publish != nil {
		publish(encoded)
	}
	return nil
}
