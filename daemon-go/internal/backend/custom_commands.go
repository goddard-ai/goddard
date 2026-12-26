package backend

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type customCommandOwner interface {
	ListCustomCommands(storage.SettingsActor) ([]storage.CustomCommandSetting, error)
	UpsertCustomCommand(storage.SettingsActor, json.RawMessage, func() (string, error), func([]byte)) ([]storage.CustomCommandSetting, error)
	RemoveCustomCommand(storage.SettingsActor, *string, *string, func([]byte)) ([]storage.CustomCommandSetting, error)
}

func isCustomCommand(kind string) bool {
	return kind == "listCustomCommands" || kind == "upsertCustomCommand" || kind == "removeCustomCommand"
}

// CustomCommandBackend connects the partial settings owner to the three
// custom-command RPCs. Managed must resolve authenticated Boss ownership for
// agent callers; a missing resolver refuses them rather than assuming authority.
type CustomCommandBackend struct {
	Owner    customCommandOwner
	Hub      *transport.Hub
	Managed  func(context.Context, string) (bool, error)
	Fallback transport.RequestBackend
}

func (b *CustomCommandBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	header, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(header["type"], &kind) != nil {
		return nil, errors.New("invalid command type")
	}
	if !isCustomCommand(kind) {
		if b.Fallback == nil {
			return nil, errors.New("command is not implemented")
		}
		return b.Fallback.Handle(ctx, request, agent)
	}
	fields, err := exactObject(request.Command, "type", "command", "id", "name")
	if err != nil {
		return nil, err
	}
	if b.Owner == nil || b.Hub == nil {
		return nil, errors.New("custom command service is unavailable")
	}
	actor := storage.SettingsActor{TaskID: agent}
	if agent != "" {
		if b.Managed == nil {
			return nil, errors.New("agent settings authority is unavailable")
		}
		actor.Managed, err = b.Managed(ctx, agent)
		if err != nil {
			return nil, err
		}
	}
	notify := func(settings []byte) {
		_ = b.Hub.BroadcastSettingsChanged(settings, transport.SubscriptionFromContext(ctx))
	}
	var commands []storage.CustomCommandSetting
	switch kind {
	case "listCustomCommands":
		commands, err = b.Owner.ListCustomCommands(actor)
	case "upsertCustomCommand":
		commands, err = b.Owner.UpsertCustomCommand(actor, fields["command"], nil, notify)
	case "removeCustomCommand":
		var id, name *string
		if raw, ok := fields["id"]; ok && json.Unmarshal(raw, &id) != nil {
			return nil, errors.New("invalid custom command identity")
		}
		if raw, ok := fields["name"]; ok && json.Unmarshal(raw, &name) != nil {
			return nil, errors.New("invalid custom command name")
		}
		commands, err = b.Owner.RemoveCustomCommand(actor, id, name, notify)
	}
	if err != nil {
		return nil, err
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "customCommands", "commands": commands}})
}
