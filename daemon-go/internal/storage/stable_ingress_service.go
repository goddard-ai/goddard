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
// resolver must keep the route's ownership stable until release is called.
// Unknown or not-yet-attached sessions return nil and are left for a later
// drain. execute must enforce agent command scope and return a host outcome.
type StableIngressRoute func(runtimeipc.ForwardedRequest) (taskID string, session runtimeipc.SessionRef, execute func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage, release func())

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
