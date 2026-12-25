package backend

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// BossControlBackend handles explicit queue priority changes through the
// daemon's lifecycle owner.
type BossControlBackend struct {
	Enabled  func(context.Context) bool
	StartNow func(context.Context, string, string) (BossSummonResult, error)
	Stop     func(context.Context, string, string) error
	Fallback transport.RequestBackend
}

func (b *BossControlBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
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
	if kind != "control" {
		return b.forward(ctx, request, agent)
	}
	operation, err = bossOperationFields(fields["operation"], "type", "sessionId", "action")
	if err != nil {
		return nil, err
	}
	action, err := commandFields(operation["action"], false)
	if err != nil {
		return nil, err
	}
	if err = json.Unmarshal(action["type"], &kind); err != nil {
		return nil, err
	}
	if kind != "startNow" && kind != "stop" {
		return b.forward(ctx, request, agent)
	}
	if _, err = bossOperationFields(operation["action"], "type"); err != nil {
		return nil, err
	}
	if b.Enabled == nil || !b.Enabled(ctx) {
		return nil, errors.New("Boss control service is unavailable")
	}
	var id string
	if err = json.Unmarshal(operation["sessionId"], &id); err != nil {
		return nil, err
	}
	id, err = wireuuid.Normalize(id)
	if err != nil {
		return nil, err
	}
	if kind == "stop" {
		if b.Stop == nil {
			return nil, errors.New("Boss stop service is unavailable")
		}
		if err := b.Stop(ctx, agent, id); err != nil {
			return nil, err
		}
		return json.RawMessage(`{"status":"ok","payload":{"type":"boss","result":{"type":"saved"}}}`), nil
	}
	if b.StartNow == nil {
		return nil, errors.New("Boss start-now service is unavailable")
	}
	result, err := b.StartNow(ctx, agent, id)
	if err != nil {
		return nil, err
	}
	return bossSummonedOutcome(result)
}

func (b *BossControlBackend) forward(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	if b.Fallback == nil {
		return nil, errors.New("command is not implemented")
	}
	return b.Fallback.Handle(ctx, request, agent)
}
