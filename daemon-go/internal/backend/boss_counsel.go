package backend

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
)

func (b *BossViewBackend) handleCounsel(ctx context.Context, agent string, raw json.RawMessage) (json.RawMessage, error) {
	op, err := bossOperationFields(raw, "type", "action")
	if err != nil {
		return nil, err
	}
	action, err := commandFields(op["action"], false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(action["type"], &kind) != nil {
		return nil, errors.New("invalid Counsel action")
	}
	keys := []string{"type"}
	switch kind {
	case "open":
		keys = append(keys, "provider", "model", "mode")
	case "view", "regenerateAvatar":
	case "rename":
		keys = append(keys, "name")
	default:
		return nil, errors.New("unsupported Counsel action")
	}
	if _, err = bossOperationFields(op["action"], keys...); err != nil {
		return nil, err
	}
	settings, err := b.activateEnabled(ctx)
	if err != nil {
		return nil, err
	}
	if !settings.Counsel {
		return nil, errors.New("Counsel is disabled by the experiment setting")
	}
	if agent != "" {
		if kind == "open" {
			return nil, errors.New("only the human can open Counsel")
		}
		if kind != "view" || b.FenceCaller == nil {
			return nil, errors.New("only the human can change Counsel's identity")
		}
		if err = b.FenceCaller(ctx, agent); err != nil {
			return nil, err
		}
	}
	if kind == "open" {
		if b.OpenCounsel == nil {
			return nil, errors.New("Counsel chat is unavailable")
		}
		var opts struct {
			Provider, Mode string
			Model          *string
		}
		if json.Unmarshal(op["action"], &opts) != nil || opts.Provider == "" || opts.Mode == "" {
			return nil, errors.New("invalid Counsel open options")
		}
		session, project, err := b.OpenCounsel(ctx, opts.Provider, opts.Model, opts.Mode)
		return bossOperationResult(map[string]any{"type": "session", "session": session, "project": project}, err)
	}
	var roster json.RawMessage
	if kind == "view" {
		if b.Snapshot == nil {
			return nil, errors.New("Counsel state unavailable")
		}
		roster, err = b.Snapshot(ctx)
	} else {
		if b.EditRoster == nil {
			return nil, errors.New("Counsel identity unavailable")
		}
		roster, err = b.EditRoster(ctx, agent, op)
	}
	if err != nil {
		return nil, err
	}
	state, err := boss.CounselState(roster, agent)
	return bossOperationResult(map[string]any{"type": "counsel", "state": state}, err)
}
