package backend

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

// AutomationReads serves desktop definitions and history and applies edits
// to the existing automation document.
type AutomationReads struct {
	Path     string
	Publish  func(json.RawMessage)
	Dispatch func(context.Context, storage.ExistingAutomationRun) error
	Fallback transport.RequestBackend
}

type AutomationDocument struct {
	Definitions []map[string]json.RawMessage `json:"automations"`
	Runs        []json.RawMessage            `json:"runs"`
}

func (b AutomationReads) Read() (AutomationDocument, error) {
	doc := AutomationDocument{Definitions: []map[string]json.RawMessage{}, Runs: []json.RawMessage{}}
	raw, err := os.ReadFile(b.Path)
	if errors.Is(err, os.ErrNotExist) {
		return doc, nil
	}
	if err != nil {
		return AutomationDocument{}, err
	}
	if err := json.Unmarshal(raw, &doc); err != nil || doc.Definitions == nil || doc.Runs == nil {
		return AutomationDocument{}, errors.New("invalid automation document")
	}
	return doc, nil
}

func (b AutomationReads) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	if string(fields["type"]) == `"runAutomationNow"` {
		if agent != "" || b.Dispatch == nil {
			return nil, errors.New("manual automation dispatch is unavailable")
		}
		fields, err := exactObject(request.Command, "type", "automationId")
		if err != nil {
			return nil, err
		}
		var id string
		if err := json.Unmarshal(fields["automationId"], &id); err != nil {
			return nil, err
		}
		var ids [3]string
		for i := range ids {
			ids[i], err = runtimeUUID()
			if err != nil {
				return nil, err
			}
		}
		accepted, err := storage.AcceptExistingAutomationRun(b.Path, id, ids[0], ids[1], ids[2], time.Now(), b.Publish)
		if err != nil {
			return nil, err
		}
		run := accepted.StoredAutomationRun
		err = b.Dispatch(ctx, accepted)
		now := time.Now().Unix()
		run.UpdatedAt = now
		if err != nil {
			run.Status, run.Error, run.FinishedAt = "failed", err.Error(), &now
		} else {
			run.Status, run.StartedAt = "running", &now
		}
		if err := storage.UpdateStoredAutomationRun(b.Path, run, b.Publish); err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "automationRun", "run": run}})
	}
	if string(fields["type"]) == `"upsertAutomation"` {
		if agent != "" {
			return nil, errors.New("only the human can edit desktop automations")
		}
		fields, err := exactObject(request.Command, "type", "input")
		if err != nil {
			return nil, err
		}
		definition, err := storage.UpsertStoredAutomation(b.Path, fields["input"], time.Now(), runtimeUUID, b.Publish)
		if err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "automation", "automation": definition}})
	}
	if string(fields["type"]) != `"getAutomations"` {
		return b.Fallback.Handle(ctx, request, agent)
	}
	if agent != "" {
		return nil, errors.New("only the human can read desktop automation settings")
	}
	if _, err := exactObject(request.Command, "type"); err != nil {
		return nil, err
	}
	doc, err := b.Read()
	if err != nil {
		return nil, err
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "automations", "state": doc}})
}
