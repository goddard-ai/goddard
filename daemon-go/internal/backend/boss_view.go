package backend

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

// BossViewBackend serves Boss views for human and scoped callers. Activate must make the Boss
// service active, including waking the queue and chains on first activation.
// Snapshot returns the service's current detached document after activation.
type BossViewBackend struct {
	Enabled  func(context.Context) bool
	Activate func(context.Context) error
	Snapshot func(context.Context) (json.RawMessage, error)
	// FenceCaller checks the scoped runtime against retired Boss generations.
	FenceCaller func(context.Context, string) error
	Fallback    transport.RequestBackend
}

func (b *BossViewBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if err = json.Unmarshal(fields["type"], &kind); err != nil {
		return nil, err
	}
	if kind != "boss" {
		return b.forward(ctx, request, agent)
	}
	fields, err = exactObject(request.Command, "type", "operation")
	if err != nil {
		return nil, err
	}
	operation, err := commandFields(fields["operation"], false)
	if err != nil {
		return nil, err
	}
	if err = json.Unmarshal(operation["type"], &kind); err != nil {
		return nil, err
	}
	if kind != "view" || (agent != "" && b.FenceCaller == nil) {
		return b.forward(ctx, request, agent)
	}
	if _, err = bossOperationFields(fields["operation"], "type"); err != nil {
		return nil, err
	}
	if b.Enabled == nil || !b.Enabled(ctx) {
		return nil, errors.New("Boss is disabled by the experiment setting")
	}
	if b.Activate == nil || b.Snapshot == nil {
		return nil, errors.New("Boss service is unavailable")
	}
	if agent != "" {
		if err = b.FenceCaller(ctx, agent); err != nil {
			return nil, err
		}
	}
	if err = b.Activate(ctx); err != nil {
		return nil, err
	}
	state, err := b.Snapshot(ctx)
	if err != nil {
		return nil, err
	}
	if len(state) == 0 {
		return nil, errors.New("Boss state is unavailable")
	}
	if agent != "" {
		state, err = boss.ProjectScopedView(state, agent)
		if err != nil {
			return nil, err
		}
	}
	type stateResult struct {
		Type  string          `json:"type"`
		State json.RawMessage `json:"state"`
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{
		"type": "boss", "result": stateResult{Type: "state", State: state},
	}})
}

func (b *BossViewBackend) forward(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	if b.Fallback == nil {
		return nil, errors.New("command is not implemented")
	}
	return b.Fallback.Handle(ctx, request, agent)
}
