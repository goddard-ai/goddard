//go:build darwin || linux

package storage

import (
	"context"
	"encoding/json"

	"github.com/goddard-ai/goddard/daemon-go/internal/resourcebroker"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type ingressResourceKey struct{}
type ingressResourceLease struct {
	manager                *StableRuntimeManager
	task, runtime, request string
	owner                  *resourcebroker.TurnOwner
	anchor                 uint32
	prepare                func(context.Context, string) (string, error)
}

// IngressResourceLease returns a preflight lease when the ingress service owns
// it. A present but mismatched lease returns a nil owner and must not fall
// back to acquiring another lease. The service releases it after reporting.
func IngressResourceLease(ctx context.Context, manager *StableRuntimeManager, task, runtime, request, action string) (*resourcebroker.TurnOwner, uint32, func(context.Context, string) (string, error), bool) {
	lease, ok := ctx.Value(ingressResourceKey{}).(*ingressResourceLease)
	if !ok {
		return nil, 0, nil, false
	}
	if manager == nil || lease.manager != manager || lease.task != task || lease.runtime != runtime || lease.request != request || action != "acquire" {
		return nil, 0, nil, true
	}
	return lease.owner, lease.anchor, lease.prepare, true
}

func (m *StableRuntimeManager) holdIngressResource(ctx context.Context, controller *runtimeipc.SharedController, task, runtime, request string, session runtimeipc.SessionRef, run func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage) (func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage, func(), bool) {
	request, err := wireuuid.Normalize(request)
	if err != nil {
		return nil, nil, false
	}
	owner, anchor, prepare, release, err := m.leaseResourceOwner(ctx, task, runtime, &session, controller, true)
	if err != nil {
		return nil, nil, false
	}
	lease := &ingressResourceLease{manager: m, task: task, runtime: runtime, request: request, owner: owner, anchor: anchor, prepare: prepare}
	return func(ctx context.Context, req runtimeipc.ForwardedRequest) json.RawMessage {
		return run(context.WithValue(ctx, ingressResourceKey{}, lease), req)
	}, release, true
}
