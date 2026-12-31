//go:build darwin || linux

package backend

import (
	"context"
	"encoding/json"
	"errors"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ResourcesBackend is an opt-in agent resource command route. Resolve must
// return the owner for the authenticated task and selected runtime, after its
// resource lifecycle has been reconciled. Its release callback must hold the
// same authority gate until the operation and event publication complete.
// The daemon owns the resolver, Boss identity and runtime retirement. Managed
// ingress acquisitions also require IngressManager to name that same manager.
type ResourcesBackend struct {
	// Resolve returns a gate-held owner and a preparation function bound to
	// that same lease. The caller releases the gate after the operation.
	Resolve func(context.Context, string, string) (*resourcebroker.TurnOwner, uint32, func(context.Context, string) (string, error), func(), error)
	// IngressManager identifies the manager whose preflight leases are trusted.
	IngressManager      *storage.StableRuntimeManager
	IsBoss              func(string) bool
	EmployeeReservation func(context.Context, string, resourcebroker.Operation) (string, error)
	Hub                 *transport.Hub
	Fallback            transport.RequestBackend
}

func (b *ResourcesBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(fields["type"], &kind) != nil {
		return nil, errors.New("invalid command type")
	}
	if kind != "agentResources" {
		if b.Fallback == nil {
			return nil, errors.New("command is not implemented")
		}
		return b.Fallback.Handle(ctx, request, agent)
	}
	fields, err = exactObject(request.Command, "type", "operation")
	if err != nil {
		return nil, err
	}
	op, err := resourcebroker.DecodeOperation(fields["operation"])
	if err != nil {
		return nil, err
	}
	task, err := wireuuid.Normalize(agent)
	if agent == "" || err != nil || task == nilTask {
		return nil, errors.New("resource reservations require a scoped task credential")
	}
	if op.Action == "admission" || op.Action == "reanchor" {
		return nil, errors.New("admission reservations are daemon-internal")
	}
	if b.IsBoss == nil || b.Resolve == nil {
		return nil, errors.New("resource authority is unavailable")
	}
	if b.IsBoss(task) && op.Action == "acquire" {
		return nil, errors.New("the boss stays available to the human — summon an employee to run workloads that reserve host resources")
	}
	owner, anchor, prepare, held := storage.IngressResourceLease(ctx, b.IngressManager, task, request.RuntimeID, request.RequestID, op.Action)
	var release func()
	if !held {
		owner, anchor, prepare, release, err = b.Resolve(ctx, task, request.RuntimeID)
	} else {
		release = func() {}
	}
	if release != nil {
		defer release()
	}
	if err != nil {
		return nil, err
	}
	if owner == nil || release == nil || owner.TaskID() != task {
		return nil, errors.New("resource authority is unavailable")
	}
	if b.EmployeeReservation != nil {
		held, err := b.EmployeeReservation(ctx, task, op)
		if err != nil {
			return nil, err
		}
		if op.Action == "acquire" && op.Parent == "" {
			op.Parent = held
		}
	}
	if op.Action == "acquire" {
		if prepare == nil {
			return nil, errors.New("resource acquisition recovery is unavailable")
		}
		id, err := resourcebroker.NewReservationID()
		if err != nil {
			return nil, err
		}
		scope, err := prepare(ctx, id)
		if err != nil {
			return nil, err
		}
		current, err := owner.AcquisitionScope()
		if err != nil {
			return nil, err
		}
		if current != scope {
			return nil, errors.New("resource turn requires reconciliation")
		}
		op.ID = id
	}
	status, err := owner.Operate(op)
	if err != nil {
		return nil, err
	}
	owner.AnchorGranted(status, anchor)
	if b.Hub != nil && status.RequestID != nil {
		title, complete := "Resource reservation ended", true
		for _, row := range status.Reservations {
			if row.ID != *status.RequestID {
				continue
			}
			complete = row.GrantedAt != nil || row.Cancelled
			if complete {
				title = "Resources: " + row.Purpose
			} else {
				title = resourceWaitingTitle(row)
			}
			break
		}
		payload, _ := json.Marshal(map[string]any{"id": "resource-" + *status.RequestID, "kind": "tool", "title": title, "detail": nil, "complete": complete})
		b.Hub.Emit(task, request.RuntimeID, transport.DriverEvent{Kind: "activity", Payload: payload}, true)
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "agentResources", "status": status}})
}

func resourceWaitingTitle(row resourcebroker.Reservation) string {
	label := "desktop input"
	if row.Resources.ResidentDevices > 0 {
		label = strings.Join(row.Resources.Exclusive, ", ")
	} else if row.Resources.NativeBuilds > 0 {
		label = "native build"
	}
	reason := "queued for host capacity"
	if row.WaitingOn != nil {
		reason = *row.WaitingOn
	}
	return "Waiting for " + label + "—" + reason
}
