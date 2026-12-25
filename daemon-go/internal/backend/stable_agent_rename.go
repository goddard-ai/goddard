package backend

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"

	"github.com/goddard-ai/goddard/daemon-go/internal/renamecard"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// RequestAgentRenameApproval publishes a daemon-owned permission card without
// holding the runtime route while waiting for a human response.
func (b *StableRuntimeBackend) RequestAgentRenameApproval(ctx context.Context, request transport.Request, task, title, current string) (bool, error) {
	if request.StableIngress && !request.DeferredIngress {
		return false, errors.New("agent rename approval requires deferred ingress")
	}
	recovery := runtimeipc.IngressRecoveryFromContext(ctx)
	if recovery != nil && (!request.StableIngress || !request.DeferredIngress || recovery.Request.RequestID != request.RequestID) {
		return false, errors.New("invalid agent rename recovery")
	}
	b.mu.Lock()
	route := b.routes[task]
	b.mu.Unlock()
	if route == nil || b.Hub == nil {
		return false, fmt.Errorf("task %s has no running runtime to show the request", task)
	}
	var id string
	var payload json.RawMessage
	if recovery == nil {
		newID := b.NewID
		if newID == nil {
			newID = runtimeUUID
		}
		var err error
		id, err = newID()
		if err != nil {
			return false, err
		}
		id, err = wireuuid.Normalize(id)
		if err != nil || id == nilTask {
			return false, errors.New("invalid agent permission identity")
		}
		id = "agent-rename-" + id
		payload, err = renamecard.Encode(id, title, current)
		if err != nil {
			return false, err
		}
	}
	route.mu.Lock()
	b.mu.Lock()
	active := b.routes[task] == route
	b.mu.Unlock()
	if !active || request.StableIngress && request.RuntimeID != route.runtime {
		route.mu.Unlock()
		return false, errors.New("agent permission runtime was replaced")
	}
	if err := ctx.Err(); err != nil {
		route.mu.Unlock()
		return false, err
	}
	var recoveredOption string
	var alreadyApplied bool
	result, err := func() (<-chan *string, error) {
		if request.StableIngress {
			owner, ok := route.owner.(interface {
				LockAgentAskPublication(context.Context) (func(), error)
				PrepareAgentRenameCard(context.Context, string, string, json.RawMessage) error
			})
			if !ok {
				return nil, errors.New("agent rename durable publication is unavailable")
			}
			unlock, err := owner.LockAgentAskPublication(ctx)
			if err != nil {
				return nil, err
			}
			if unlock == nil {
				return nil, errors.New("agent rename publication gate is unavailable")
			}
			defer unlock()
			if recovery != nil {
				claimer, ok := route.owner.(interface {
					ClaimPreparedAgentRename(context.Context, string, *runtimeipc.InspectedIngress) (string, json.RawMessage, string, bool, error)
				})
				if !ok {
					return nil, errors.New("agent rename takeover is unavailable")
				}
				var err error
				id, payload, recoveredOption, alreadyApplied, err = claimer.ClaimPreparedAgentRename(ctx, route.runtime, recovery)
				if err != nil {
					return nil, err
				}
				if _, err = renamecard.Validate(payload, id, title); err != nil {
					return nil, err
				}
				if recoveredOption != "" {
					return nil, nil
				}
			} else if err := owner.PrepareAgentRenameCard(ctx, request.RequestID, id, payload); err != nil {
				return nil, err
			}
			if err := ctx.Err(); err != nil {
				return nil, err
			}
		}
		if request.StableIngress {
			return b.Hub.ParkDurableAgentPermission(task, route.runtime, id, payload)
		}
		return b.Hub.ParkAgentPermission(task, route.runtime, id, payload)
	}()
	route.mu.Unlock()
	if err != nil {
		return false, err
	}
	var option *string
	if recoveredOption != "" {
		completion := runtimeipc.IngressCompletionFromContext(ctx)
		if completion == nil {
			return false, errors.New("agent rename completion is unavailable")
		}
		// A previous daemon may have published this card before recording its
		// answer. Withdraw it only after the recovered receipt is durable.
		go func() {
			if <-completion.Done() == nil {
				settled, _ := json.Marshal(map[string]string{"requestId": id})
				b.Hub.Emit(task, route.runtime, transport.DriverEvent{Kind: "requestSettled", Payload: settled}, true)
			}
		}()
		option = &recoveredOption
	} else {
		select {
		case option = <-result:
		case <-ctx.Done():
			b.Hub.CancelAgentPermission(task, route.runtime, id)
			option = <-result
		}
	}
	if option == nil {
		return false, errors.New("the rename request went unanswered")
	}
	if *option != "once" && *option != "always" {
		return false, fmt.Errorf("the rename to %q was declined", title)
	}
	return alreadyApplied, nil
}
