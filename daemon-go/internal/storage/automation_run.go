package storage

import (
	"crypto/subtle"
	"encoding/json"
	"errors"
	"os"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type StoredAutomationRun struct {
	ID           string                    `json:"id"`
	AutomationID string                    `json:"automationId"`
	Trigger      string                    `json:"trigger"`
	Status       string                    `json:"status"`
	ScheduledFor int64                     `json:"scheduledFor"`
	CreatedAt    int64                     `json:"createdAt"`
	UpdatedAt    int64                     `json:"updatedAt"`
	SessionID    string                    `json:"sessionId,omitempty"`
	MessageID    string                    `json:"messageId,omitempty"`
	TurnID       string                    `json:"turnId,omitempty"`
	StartedAt    *int64                    `json:"startedAt,omitempty"`
	FinishedAt   *int64                    `json:"finishedAt,omitempty"`
	Error        string                    `json:"error,omitempty"`
	RefusalKey   string                    `json:"refusalKey,omitempty"`
	Precheck     *AutomationPrecheckResult `json:"precheck,omitempty"`
}

type AutomationPrecheck struct {
	Command        string
	TimeoutSeconds *uint64
}

type AutomationPrecheckResult struct {
	Passed   bool   `json:"passed"`
	ExitCode *int   `json:"exitCode"`
	Detail   string `json:"detail,omitempty"`
}

type ExistingAutomationRun struct {
	StoredAutomationRun
	Provider, Model, Prompt, Workspace, ProjectPath, Name string
	BaseBranch                                            *string
	Check                                                 *AutomationPrecheck
}

// AcceptExistingAutomationRun records a manual or scheduled attempt and binds its
// transcript identities before the provider can observe the prompt.
func AcceptExistingAutomationRun(path, automationID, runID, messageID, turnID string, now time.Time, trigger, webhookKey string, knownTask func(string) bool, publish func(json.RawMessage)) (ExistingAutomationRun, error) {
	var result ExistingAutomationRun
	var disabledWebhook bool
	scheduled := trigger == "scheduled"
	id, err := wireuuid.Normalize(automationID)
	if err != nil {
		return result, err
	}
	err = updateAutomationRuns(path, publish, func(doc map[string]json.RawMessage, runs []json.RawMessage) ([]json.RawMessage, error) {
		var definitions []struct {
			ID, Workspace, SessionID, Provider, Model, Prompt, ProjectPath, Name string
			Enabled                                                              bool
			Precheck                                                             *AutomationPrecheck
			Schedule                                                             json.RawMessage
			Timezone                                                             string
			CreatedAt                                                            int64
			NextRunAt                                                            *int64
			MissedRunGraceMinutes                                                *uint32
			BaseBranch                                                           *string
			ReuseSession                                                         bool
			LastSessionID                                                        string
			WebhookSecret                                                        string
		}
		if err := json.Unmarshal(doc["automations"], &definitions); err != nil {
			return nil, err
		}
		for index, definition := range definitions {
			if definition.ID != id {
				continue
			}
			if trigger == "webhook" && (definition.WebhookSecret == "" ||
				subtle.ConstantTimeCompare([]byte(definition.WebhookSecret), []byte(webhookKey)) != 1) {
				return nil, ErrUnknownAutomation
			}
			workspace := definition.Workspace
			if workspace == "" {
				workspace = "local"
			}
			disabledWebhook = trigger == "webhook" && !definition.Enabled
			if (!definition.Enabled && !disabledWebhook) || (workspace != "existing" && workspace != "local" && workspace != "worktree") {
				if scheduled {
					return nil, errAutomationNotDue
				}
				return nil, errors.New("automation runs require an enabled local, worktree, or existing-task definition")
			}
			task := runID
			if workspace == "existing" && !disabledWebhook {
				var err error
				task, err = wireuuid.Normalize(definition.SessionID)
				if err != nil {
					return nil, err
				}
			}
			if !disabledWebhook && workspace != "existing" && definition.ReuseSession && knownTask != nil && definition.LastSessionID != "" {
				lastTask, err := wireuuid.Normalize(definition.LastSessionID)
				if err != nil {
					return nil, err
				}
				if knownTask(lastTask) {
					task, workspace = lastTask, "existing"
				}
			}
			occurrence, missed := now.Unix(), false
			var nextScheduled *int64
			if scheduled {
				if !saveNonNull(definition.Schedule) || (definition.NextRunAt != nil && *definition.NextRunAt > now.Unix()) {
					return nil, errAutomationNotDue
				}
				cron, zone, err := compileAutomationSchedule(definition.Schedule, definition.Timezone)
				if err != nil {
					return nil, err
				}
				latest, ok := cron.latest(zone, now)
				if !ok || latest.Unix() < definition.CreatedAt {
					return nil, errAutomationNotDue
				}
				occurrence = latest.Unix()
				for _, raw := range runs {
					var recorded StoredAutomationRun
					if err := json.Unmarshal(raw, &recorded); err != nil {
						return nil, err
					}
					if recorded.AutomationID == id && recorded.Trigger == trigger && recorded.ScheduledFor >= occurrence {
						return nil, errAutomationNotDue
					}
				}
				missed = definition.MissedRunGraceMinutes == nil || now.Unix()-occurrence > int64(*definition.MissedRunGraceMinutes)*60
				if next, err := cron.next(zone, now); err == nil {
					stamp := next.Unix()
					nextScheduled = &stamp
				}

			}
			now := now.Unix()
			result = ExistingAutomationRun{
				StoredAutomationRun: StoredAutomationRun{ID: runID, AutomationID: id, Trigger: trigger, Status: "pending",
					ScheduledFor: occurrence, CreatedAt: now, UpdatedAt: now, SessionID: task, MessageID: messageID, TurnID: turnID},
				Provider: definition.Provider, Model: definition.Model, Prompt: definition.Prompt,
				Workspace: workspace, ProjectPath: definition.ProjectPath, Name: definition.Name, BaseBranch: definition.BaseBranch, Check: definition.Precheck,
			}
			if missed {
				result.Status, result.Error, result.RefusalKey = "skippedMissed", "scheduled occurrence expired", "missed"
			}
			if disabledWebhook {
				result.Status, result.Error, result.RefusalKey = "skippedUnavailable", "the automation is disabled", "unavailable:disabled"
			}
			if result.Status != "pending" {
				result.SessionID, result.MessageID, result.TurnID = "", "", ""
				result.StartedAt, result.FinishedAt = &now, &now
			}
			var rows []map[string]json.RawMessage
			if err := json.Unmarshal(doc["automations"], &rows); err != nil {
				return nil, err
			}
			row := rows[index]
			row["lastRunAt"], _ = json.Marshal(now)
			row["lastRunStatus"], _ = json.Marshal(result.Status)
			row["updatedAt"], _ = json.Marshal(now)
			if result.RefusalKey != "" {
				row["lastRefusalKey"], _ = json.Marshal(result.RefusalKey)
			} else {
				delete(row, "lastRefusalKey")
			}
			if scheduled {
				row["nextRunAt"], _ = json.Marshal(nextScheduled)
			}
			doc["automations"], err = json.Marshal(rows)
			if err != nil {
				return nil, err
			}
			entry, err := json.Marshal(result.StoredAutomationRun)
			if err != nil {
				return nil, err
			}
			return trimAutomationRuns(append([]json.RawMessage{entry}, runs...), id)
		}
		return nil, ErrUnknownAutomation
	})
	if errors.Is(err, errAutomationNotDue) {
		return ExistingAutomationRun{}, nil
	}
	if err == nil && disabledWebhook {
		err = errors.New("the automation is disabled")
	}
	return result, err
}

var ErrUnknownAutomation = errors.New("unknown automation")

var errAutomationNotDue = errors.New("automation has no unrecorded due occurrence")

func UpdateStoredAutomationRun(path string, run StoredAutomationRun, publish func(json.RawMessage)) error {
	return updateAutomationRuns(path, publish, func(doc map[string]json.RawMessage, rows []json.RawMessage) ([]json.RawMessage, error) {
		newest := ""
		for i, raw := range rows {
			var existing StoredAutomationRun
			if err := json.Unmarshal(raw, &existing); err != nil {
				return nil, err
			}
			if newest == "" && existing.AutomationID == run.AutomationID {
				newest = existing.ID
			}
			if existing.ID != run.ID {
				continue
			}
			if existing.Status != "pending" && existing.Status != "running" {
				return rows, nil
			}
			var fields map[string]json.RawMessage
			if err := json.Unmarshal(raw, &fields); err != nil {
				return nil, err
			}
			updates, err := json.Marshal(run)
			if err != nil {
				return nil, err
			}
			var changed map[string]json.RawMessage
			if err := json.Unmarshal(updates, &changed); err != nil {
				return nil, err
			}
			delete(fields, "error")
			delete(fields, "refusalKey")
			for key, value := range changed {
				fields[key] = value
			}
			rows[i], err = json.Marshal(fields)
			if err != nil {
				return nil, err
			}
			if newest != run.ID {
				return rows, nil
			}
			var definitions []map[string]json.RawMessage
			if err := json.Unmarshal(doc["automations"], &definitions); err != nil {
				return nil, err
			}
			for _, definition := range definitions {
				if jsonString(definition["id"]) != run.AutomationID {
					continue
				}
				definition["lastRunStatus"], _ = json.Marshal(run.Status)
				definition["updatedAt"], _ = json.Marshal(run.UpdatedAt)
				if run.RefusalKey == "" {
					delete(definition, "lastRefusalKey")
				} else {
					definition["lastRefusalKey"], _ = json.Marshal(run.RefusalKey)
				}
				if run.Status == "running" || run.Status == "completed" {
					definition["lastSessionId"], _ = json.Marshal(run.SessionID)
				}
				break
			}
			doc["automations"], err = json.Marshal(definitions)
			return rows, err
		}
		var definitions []struct{ ID string }
		if err := json.Unmarshal(doc["automations"], &definitions); err != nil {
			return nil, err
		}
		for _, definition := range definitions {
			if definition.ID == run.AutomationID {
				return nil, errors.New("automation run is unavailable")
			}
		}
		// The definition and run may have been deleted during dispatch.
		return rows, nil
	})
}

func updateAutomationRuns(path string, publish func(json.RawMessage), change func(map[string]json.RawMessage, []json.RawMessage) ([]json.RawMessage, error)) error {
	automationDocumentWrite.Lock()
	defer automationDocumentWrite.Unlock()
	raw, err := os.ReadFile(path)
	if errors.Is(err, os.ErrNotExist) {
		return ErrUnknownAutomation
	}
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
