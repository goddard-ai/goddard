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
		if kind != "view" || b.FenceCaller == nil {
			return nil, errors.New("only the human can change Counsel's identity")
		}
		if err = b.FenceCaller(ctx, agent); err != nil {
			return nil, err
		}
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
