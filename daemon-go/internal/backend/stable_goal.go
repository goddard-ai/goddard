package backend

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func (b *StableRuntimeBackend) handleStableGoal(ctx context.Context, route *stableStopRoute, request transport.Request) (json.RawMessage, error) {
	fields, err := exactObject(request.Command, "type", "operation")
	if err != nil {
		return nil, err
	}
	op, err := exactObject(fields["operation"], "kind", "objective", "status", "replace")
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(op["kind"], &kind) != nil {
		return nil, errors.New("missing goal operation")
	}
	switch kind {
	case "clear", "refresh":
		if len(op) != 1 {
			return nil, errors.New("unexpected goal fields")
		}
	case "set":
		var params struct {
			Objective *string
			Status    *string
			Replace   *bool
		}
		if json.Unmarshal(fields["operation"], &params) != nil || params.Replace == nil {
			return nil, errors.New("invalid goal parameters")
		}
		if params.Status != nil {
			switch *params.Status {
			case "active", "paused", "blocked", "usageLimited", "budgetLimited", "complete":
			default:
				return nil, errors.New("invalid goal status")
			}
		}
	default:
		return nil, errors.New("invalid goal operation")
	}
	owner, ok := route.owner.(interface {
		ApplyThreadGoal(context.Context, string, json.RawMessage) error
	})
	if !ok {
		return nil, errors.New("native thread goals are unavailable")
	}
	id, err := wireuuid.Normalize(request.RequestID)
	if err != nil {
		return nil, err
	}
	// Fire-and-forget notifications share a nil wire ID but each one
	// represents a separate provider operation.
	if id == "00000000-0000-0000-0000-000000000000" {
		id, err = runtimeUUID()
		if err != nil {
			return nil, err
		}
	}
	if err = owner.ApplyThreadGoal(ctx, id, fields["operation"]); err != nil {
		if !errors.Is(err, storage.ErrGoalRejected) && !errors.Is(err, storage.ErrGoalUncertain) {
			return nil, err
		}
		if kind != "refresh" {
			detail, _ := json.Marshal(err.Error())
			b.Hub.Emit(request.SessionID, route.runtime, transport.DriverEvent{Kind: "error", Payload: detail}, true)
		}
	}
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}
