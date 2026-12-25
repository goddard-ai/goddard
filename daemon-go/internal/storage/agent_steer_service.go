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

// serveAgentSteerUnderControl advances only one durable identity. The caller
// holds the controller ingress gate and must negotiate steer capability before
// entering. Incomplete or ambiguous outcomes remain pending for reconciliation.
func (m *StableRuntimeManager) serveAgentSteerUnderControl(ctx context.Context, config *ExperimentalAgentPromptIngressConfig, controller *runtimeipc.SharedController, service *runtimeipc.Client, source, target string, request runtimeipc.ForwardedRequest, advance ...agentSteerFenceAdvance) error {
	if m == nil || m.live == nil || m.live.db == nil || config == nil || config.Settings == nil || config.Authorize == nil || config.PublishSteer == nil || controller == nil || service == nil || ctx == nil || len(advance) > 1 {
		return errors.New("agent steer service is unavailable")
	}
	namespace, instance := controller.Identity()
	epoch := controller.Grant().Epoch
	load := func() (*recoveredAgentSteer, error) {
		conn, err := m.live.db.Conn(ctx)
		if err != nil {
			return nil, err
		}
		defer conn.Close()
		return loadAgentSteerForRequest(ctx, conn, source, target, namespace, instance, epoch, request)
	}
	current, err := load()
	if err != nil {
		if err = m.takeoverAgentSteerUnderControl(ctx, controller, service, source, target, request); err != nil {
			var network net.Error
			var host *runtimeipc.HostError
			if ctx.Err() != nil || errors.As(err, &network) || errors.Is(err, io.EOF) || errors.Is(err, io.ErrUnexpectedEOF) || (errors.As(err, &host) && (host.Code == "staleEpoch" || host.Code == "noControl" || host.Code == "unauthorized")) {
				return err
			}
			return errAgentPromptGateBusy // Leave an individual unproven handoff fenced for retry.
		}
		current, err = load()
		if err != nil || current == nil {
			return errors.New("agent steer takeover requires reconciliation")
		}
	}
	nowMS := func() uint64 { return uint64(time.Now().UnixMilli()) }
	authorize := func(ctx context.Context, conn *sql.Conn) error {
		return config.Authorize(ctx, conn, source, target, request)
	}
	if current == nil {
		command, err := attachmentID()
		if err != nil {
			return err
		}
		delivery, err := attachmentID()
		if err != nil {
			return err
		}
		prepared, err := m.prepareManagedAgentSteerUnderControl(ctx, config.Settings, controller, service, source, target, request, command, delivery, nowMS, authorize, advance...)
		if err != nil {
			return err
		}
		current = &recoveredAgentSteer{intent: *prepared, phase: "prepared"}
	}
	if len(advance) == 1 && advance[0] != nil {
		conn, e := m.live.db.Conn(ctx)
		if e != nil {
			return e
		}
		e = validateAgentSteerCompatibilityBinding(ctx, conn, controller, request.RequestID)
		_ = conn.Close()
		if e != nil {
			return e
		}
	}
	if current.phase == "prepared" {
		attempted, receipt, err := m.beginAndDispatchManagedAgentSteerUnderControl(ctx, config.Settings, controller, service, current.intent, nowMS, authorize)
		if err != nil {
			return nil // Keep the durable preparation or attempt for reconciliation.
		}
		if attempted == nil || receipt == nil {
			return errors.New("agent steer attempt requires reconciliation")
		}
		if err = m.recordManagedAgentSteerReceiptUnderControl(ctx, controller, *attempted, *receipt); err != nil {
			return nil // Query the original command on the next drain.
		}
		current, err = load()
		if err != nil || current == nil {
			return errors.New("agent steer receipt requires reconciliation")
		}
	}
	return m.recoverAttemptedAgentSteerUnderControl(ctx, controller, service, source, target, request, current, config.PublishSteer, config.ReleaseSteer)
}

// recoverAttemptedAgentSteerUnderControl never dispatches a command. It is
// also used by the bounded scanner when the host no longer drains a request.
func (m *StableRuntimeManager) recoverAttemptedAgentSteerUnderControl(ctx context.Context, controller *runtimeipc.SharedController, service *runtimeipc.Client, source, target string, request runtimeipc.ForwardedRequest, current *recoveredAgentSteer, publish func(string, string, string, string, json.RawMessage) error, release func(string, string, string)) error {
	if current == nil || !oneOf(current.phase, "attempting", "recorded") || publish == nil {
		return errors.New("agent steer recovery requires an attempted command")
	}
	var err error
	if current.phase == "attempting" {
		if err = m.recoverManagedAgentSteerReceiptUnderControl(ctx, controller, current.intent); err != nil {
			return nil // Missing evidence never authorizes another send.
		}
		namespace, instance := controller.Identity()
		conn, e := m.live.db.Conn(ctx)
		if e != nil {
			return e
		}
		current, err = loadAgentSteerForRequest(ctx, conn, source, target, namespace, instance, controller.Grant().Epoch, request)
		_ = conn.Close()
		if err != nil || current == nil {
			return errors.New("agent steer receipt requires reconciliation")
		}
	}
	if current.phase != "recorded" || current.receipt == nil {
		return nil
	}
	fields, err := strictFields(current.receipt.Disposition, "state")
	if err != nil {
		return err
	}
	state := jsonString(fields["state"])
	if state != "providerAccepted" && state != "rejected" {
		return nil // Uncertain outcomes never authorize a result.
	}
	if !current.settled {
		if state == "rejected" {
			err = m.settleRejectedAgentSteerUnderControl(ctx, controller, current.intent)
		} else {
			_, err = m.settleManagedAgentSteerUnderControl(ctx, controller, current.intent, uint64(time.Now().Unix()))
		}
		if err != nil {
			return err
		}
	}
	err = m.reportSettledAgentSteerUnderControl(ctx, controller, service, source, target, request, publish, release)
	if err == nil {
		return nil
	}
	var network net.Error
	var host *runtimeipc.HostError
	if ctx.Err() != nil || errors.As(err, &network) || errors.Is(err, io.EOF) || errors.Is(err, io.ErrUnexpectedEOF) || (errors.As(err, &host) && (host.Code == "staleEpoch" || host.Code == "noControl" || host.Code == "unauthorized")) {
		return err
	}
	// The action is settled; leave its receipt for the bounded recovery scan
	// instead of terminating the shared ingress service on a local write fault.
	return errAgentPromptGateBusy
}
