package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"io"
	"net"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// StableIngressRoute resolves one currently attached session generation. The
// resolver must retain the selected attachment until release is called and
// confirm its owner and generation before returning it. As in the Rust host,
// an effect already selected can finish while the attachment is retiring.
// Unknown or not-yet-attached sessions return nil and are left for a later
// drain. execute must enforce agent command scope and return a host outcome.
type StableIngressRoute func(runtimeipc.ForwardedRequest) (taskID string, session runtimeipc.SessionRef, execute func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage, release func())

// IngressRoute resolves requests only to a current, live attachment owned by
// the given controller. The executor receives the task and runtime identities
// from that attachment, never from the request subject. It must enforce agent
// scope and return a ForwardedOutcome. Keeping a pointer to the attachment
// mirrors Rust's retained link: detachment prevents later routing but does not
// invalidate an effect already selected for execution.
func (m *StableRuntimeManager) IngressRoute(controller *runtimeipc.SharedController, execute func(context.Context, string, string, runtimeipc.ForwardedRequest) json.RawMessage) StableIngressRoute {
	return func(request runtimeipc.ForwardedRequest) (string, runtimeipc.SessionRef, func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage, func()) {
		if m == nil || controller == nil || execute == nil {
			return "", runtimeipc.SessionRef{}, nil, nil
		}
		m.mu.Lock()
		candidates := make([]*ManagedStableAttachment, 0, len(m.attachments))
		for _, attachment := range m.attachments {
			candidates = append(candidates, attachment)
		}
		m.mu.Unlock()
		var selected *ManagedStableAttachment
		var selectedRef runtimeipc.SessionRef
		for _, candidate := range candidates {
			candidate.mu.Lock()
			if candidate.closed || candidate.manager != m || candidate.attachment == nil || candidate.owner != controller {
				candidate.mu.Unlock()
				continue
			}
			m.mu.Lock()
			current := m.attachments[candidate.taskID] == candidate
			m.mu.Unlock()
			candidate.attachment.mu.Lock()
			row := candidate.attachment.row
			live := !candidate.attachment.stopped && !candidate.attachment.gate.terminated && row.Status == "live"
			candidate.attachment.mu.Unlock()
			candidate.mu.Unlock()
			ref := runtimeipc.SessionRef{SessionID: row.RuntimeSessionID, Generation: row.Generation}
			if current && live && ref == request.Session {
				if selected != nil {
					return "", runtimeipc.SessionRef{}, nil, nil
				}
				selected, selectedRef = candidate, ref
			}
		}
		if selected == nil {
			return "", runtimeipc.SessionRef{}, nil, nil
		}
		task := selected.taskID
		return task, selectedRef, func(ctx context.Context, forwarded runtimeipc.ForwardedRequest) json.RawMessage {
			return execute(ctx, task, selectedRef.SessionID, forwarded)
		}, func() { _ = selected }
	}
}

// ServiceStableIngress drains one page over a dedicated service connection.
// All effects are serialized under the shared controller's ingress gate and
// preceded by a fresh epoch check. Reporting failures leave the durable receipt
// in place; callers reconnect and drain again without repeating the effect.
func ServiceStableIngress(ctx context.Context, controller *runtimeipc.SharedController, service *runtimeipc.Client, db *sql.DB, route StableIngressRoute, now uint64, waitMS uint64) error {
	if controller == nil || service == nil || db == nil || route == nil {
		return errors.New("runtime ingress service is not initialized")
	}
	epoch := controller.Grant().Epoch
	requests, err := service.ServiceDrain(ctx, epoch, waitMS)
	if err != nil {
		return err
	}
	for _, request := range requests {
		err = controller.WithIngressControl(ctx, func() error {
			task, session, execute, release := route(request)
			if release != nil {
				defer release()
			}
			if execute == nil || release == nil {
				return nil
			}
			outcome := ServeStableIngress(ctx, db, task, session, request, now, execute)
			_, err := service.ServiceResult(ctx, epoch, request.RequestID, outcome)
			return err
		})
		if err != nil {
			return err
		}
	}
	return nil
}

// RunStableIngressService runs until cancelled or a non-transport failure
// requires supervision. It reconnects torn service streams without acquiring
// another epoch or repeating an effect. The caller owns its lifetime and must
// provide a route resolver before starting it.
func RunStableIngressService(ctx context.Context, controller *runtimeipc.SharedController, db *sql.DB, route StableIngressRoute) error {
	if controller == nil || db == nil || route == nil {
		return errors.New("runtime ingress service is not initialized")
	}
	var service *runtimeipc.Client
	defer func() {
		if service != nil {
			_ = service.Close()
		}
	}()
	for {
		if err := ctx.Err(); err != nil {
			return err
		}
		var err error
		if service == nil {
			service, err = controller.OpenServiceStream(ctx)
		}
		if err == nil {
			err = ServiceStableIngress(ctx, controller, service, db, route, uint64(time.Now().Unix()), 200)
		}
		if err != nil {
			if ctx.Err() != nil {
				return ctx.Err()
			}
			var network net.Error
			if !errors.As(err, &network) && !errors.Is(err, io.EOF) && !errors.Is(err, io.ErrUnexpectedEOF) {
				return err
			}
			if service != nil {
				_ = service.Close()
				service = nil
			}
		}
		// A forwarded request with no attached owner remains immediately
		// readable, so bound polling even when the host returns without wait.
		timer := time.NewTimer(100 * time.Millisecond)
		select {
		case <-ctx.Done():
			timer.Stop()
			return ctx.Err()
		case <-timer.C:
		}
	}
}
