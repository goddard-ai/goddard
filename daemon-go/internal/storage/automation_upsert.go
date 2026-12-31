package storage

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// UpsertStoredAutomation replaces editable fields in the Rust document,
// preserving the existing run history and unknown persisted fields.
func UpsertStoredAutomation(path string, raw json.RawMessage, now time.Time, newID func() (string, error), publish func(json.RawMessage)) (json.RawMessage, error) {
	var input map[string]json.RawMessage
	if err := json.Unmarshal(raw, &input); err != nil || input == nil {
		return nil, errors.New("invalid automation definition")
	}
	var fields struct {
		ID, Name, Prompt, Provider, ProjectPath, Workspace, BaseBranch, SessionID, Timezone string
		Enabled, Webhook                                                                    bool
	}
	if err := json.Unmarshal(raw, &fields); err != nil {
		return nil, err
	}
	if strings.TrimSpace(fields.Name) == "" || strings.TrimSpace(fields.Prompt) == "" || !filepath.IsAbs(fields.ProjectPath) {
		return nil, errors.New("an automation requires a name, prompt, and absolute project path")
	}
	if fields.Provider != "codex" && !stableACPProvider(fields.Provider) {
		return nil, errors.New("automation provider is unavailable in the Go daemon")
	}
	if fields.SessionID != "" {
		id, err := wireuuid.Normalize(fields.SessionID)
		if err != nil {
			return nil, err
		}
		input["sessionId"], _ = json.Marshal(id)
	}
	switch fields.Workspace {
	case "", "local":
		input["workspace"] = json.RawMessage(`"local"`)
	case "existing":
		if fields.SessionID == "" {
			return nil, errors.New("an existing-task automation requires a target task")
		}
	case "worktree":
		if strings.TrimSpace(fields.BaseBranch) == "" {
			return nil, errors.New("worktree automations require a base branch")
		}
	default:
		return nil, errors.New("invalid automation workspace")
	}
	if fields.Enabled && !saveNonNull(input["schedule"]) && !fields.Webhook {
		return nil, errors.New("an enabled automation requires a schedule or a webhook")
	}
	var next *int64
	if saveNonNull(input["schedule"]) {
		occurrence, err := nextAutomationRun(input["schedule"], fields.Timezone, now)
		if err != nil {
			return nil, err
		}
		if fields.Enabled {
			stamp := occurrence.Unix()
			next = &stamp
		}
	}
	editable := []string{"name", "prompt", "provider", "model", "projectPath", "workspace", "baseBranch", "sessionId", "schedule", "timezone", "enabled", "precheck", "missedRunGraceMinutes", "reuseSession"}
	allowed := map[string]bool{"id": true, "webhook": true}
	for _, key := range editable {
		allowed[key] = true
	}
	for key := range input {
		if !allowed[key] {
			return nil, fmt.Errorf("unknown automation field %q", key)
		}
	}
	if err := validateAutomationOptionTypes(raw); err != nil {
		return nil, err
	}

	automationDocumentWrite.Lock()
	defer automationDocumentWrite.Unlock()
	doc := map[string]json.RawMessage{"automations": json.RawMessage("[]"), "runs": json.RawMessage("[]")}
	saved, err := os.ReadFile(path)
	if err == nil {
		if err = json.Unmarshal(saved, &doc); err != nil || doc == nil {
			return nil, errors.New("invalid stored automation document")
		}
	} else if !errors.Is(err, os.ErrNotExist) {
		return nil, err
	}
	var definitions []map[string]json.RawMessage
	if err = json.Unmarshal(doc["automations"], &definitions); err != nil || definitions == nil {
		return nil, errors.New("invalid stored automation definitions")
	}
	var target map[string]json.RawMessage
	if fields.ID != "" {
		id, err := wireuuid.Normalize(fields.ID)
		if err != nil {
			return nil, err
		}
		for _, definition := range definitions {
			if jsonString(definition["id"]) == id {
				if target != nil {
					return nil, errors.New("duplicate automation identity")
				}
				target = definition
			}
		}
		if target == nil {
			return nil, errors.New("unknown automation")
		}
	} else {
		id, err := newID()
		if err != nil {
			return nil, err
		}
		target = make(map[string]json.RawMessage)
		target["id"], _ = json.Marshal(id)
		target["createdAt"], _ = json.Marshal(now.Unix())
		definitions = append(definitions, target)
	}
	for _, key := range editable {
		if value, ok := input[key]; ok {
			target[key] = value
		} else {
			delete(target, key)
		}
	}
	if !fields.Webhook {
		delete(target, "webhookSecret")
	} else if jsonString(target["webhookSecret"]) == "" {
		secret, err := newID()
		if err != nil {
			return nil, err
		}
		target["webhookSecret"], _ = json.Marshal(strings.ReplaceAll(secret, "-", ""))
	}
	target["updatedAt"], _ = json.Marshal(now.Unix())
	target["nextRunAt"], _ = json.Marshal(next)
	doc["automations"], err = json.Marshal(definitions)
	if err != nil {
		return nil, err
	}
	encoded, err := json.Marshal(doc)
	if err != nil {
		return nil, err
	}
	if err := writeSettingsAtomic(path, encoded); err != nil {
		return nil, err
	}
	if publish != nil {
		publish(encoded)
	}
	return json.Marshal(target)
}

func validateAutomationOptionTypes(raw json.RawMessage) error {
	var fields struct {
		Model    *string
		Precheck *struct {
			Command        *string
			TimeoutSeconds *uint64
		}
		MissedRunGraceMinutes *uint32
		ReuseSession          bool
	}
	if err := json.Unmarshal(raw, &fields); err != nil {
		return err
	}
	if fields.Precheck != nil && fields.Precheck.Command == nil {
		return errors.New("automation precheck requires a command")
	}
	return nil
}
