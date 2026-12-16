package backend

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type ScratchBackend struct {
	Store    *storage.ScratchStore
	Fallback transport.RequestBackend
}

func (b *ScratchBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(fields["type"], &kind) != nil {
		return nil, errors.New("invalid command type")
	}
	if kind != "agentScratch" {
		if b.Fallback == nil {
			return nil, errors.New("command is not implemented")
		}
		return b.Fallback.Handle(ctx, request, agent)
	}
	fields, err = exactObject(request.Command, "type", "operation")
	if err != nil {
		return nil, err
	}
	op, err := exactObject(fields["operation"], "type")
	if err != nil {
		return nil, err
	}
	var action string
	if json.Unmarshal(op["type"], &action) != nil {
		return nil, errors.New("invalid scratch operation")
	}
	var name *string
	switch action {
	case "get":
		op, err = exactObject(fields["operation"], "type", "name")
		if err != nil {
			return nil, err
		}
		if raw, ok := op["name"]; ok && json.Unmarshal(raw, &name) != nil {
			return nil, errors.New("invalid scratch name")
		}
	case "list":
		if _, err = exactObject(fields["operation"], "type"); err != nil {
			return nil, err
		}
	default:
		return nil, errors.New("invalid scratch operation")
	}
	caller := agent
	if caller == "" {
		caller = request.SessionID
	}
	if caller == "" || caller == nilTask {
		return nil, errors.New("scratch requires a scoped task credential")
	}
	path, entries, err := b.Store.Access(caller, name, action == "list")
	if err != nil {
		return nil, err
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "agentScratch", "path": path, "entries": entries}})
}
