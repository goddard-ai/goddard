package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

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
