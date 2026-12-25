package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

type agentPromptController interface {
	stableCommandOwner
	Identity() (string, string)
	Grant() runtimeipc.ControlGrant
	WithIngressControl(context.Context, func() error) error
}

type agentPromptInspector interface {
	ServiceIngressInspect(context.Context, uint64, runtimeipc.SessionRef, string) (*runtimeipc.InspectedIngress, error)
}

type agentPromptPendingReader interface {
	PendingRequestSet(context.Context, uint64, runtimeipc.SessionRef) (runtimeipc.PendingRequestSet, error)
}

func agentPromptPendingSnapshot(ctx context.Context, controller agentPromptController, epoch uint64, ref runtimeipc.SessionRef) (runtimeipc.PendingRequestSet, error) {
	if shared, ok := controller.(*runtimeipc.SharedController); ok {
		stream, err := shared.OpenStream(ctx)
		if err != nil {
			return runtimeipc.PendingRequestSet{}, err
		}
		defer stream.Close()
		return stream.PendingRequestSet(ctx, epoch, ref)
	}
	if reader, ok := controller.(agentPromptPendingReader); ok {
		return reader.PendingRequestSet(ctx, epoch, ref)
	}
	return runtimeipc.PendingRequestSet{}, errors.New("agent prompt target observation is unavailable")
}

// commitManagedAgentPromptQueue re-inspects a host request under its controller
// gate and constructs checkpoint proofs from the locked task owners. authorize
// is trusted daemon code: it must only read transaction-local settings and
// target authority, and must not call a host, attachment, manager or UI. This
// method records a queue entry and receipt; it does not schedule delivery and
// must not be exposed until the queue drainer and recovery are connected. The
// caller must not already hold the controller's ingress gate.
func (m *StableRuntimeManager) commitManagedAgentPromptQueue(ctx context.Context, controller *runtimeipc.SharedController, source, target string, expected runtimeipc.ForwardedRequest, nowMS func() uint64, authorize func(context.Context, *sql.Conn) error) ([]json.RawMessage, error) {
	if ctx == nil || controller == nil {
		return nil, errors.New("agent prompt ingress is unavailable")
	}
	service, err := controller.OpenServiceStream(ctx)
	if err != nil {
		return nil, err
	}
	defer service.Close()
	return m.commitManagedAgentPromptQueueWithInspector(ctx, controller, service, source, target, expected, nowMS, authorize)
}

// The inspector must be an epoch-bound stream opened by controller. This
// private seam permits deterministic host-evidence tests.
func (m *StableRuntimeManager) commitManagedAgentPromptQueueWithInspector(ctx context.Context, controller agentPromptController, inspector agentPromptInspector, source, target string, expected runtimeipc.ForwardedRequest, nowMS func() uint64, authorize func(context.Context, *sql.Conn) error) ([]json.RawMessage, error) {
	if ctx == nil || m == nil || m.live == nil || m.live.db == nil || controller == nil || inspector == nil || nowMS == nil || authorize == nil {
		return nil, errors.New("agent prompt ingress is unavailable")
	}
	var queued []json.RawMessage
	err := controller.WithIngressControl(ctx, func() error {
		var err error
		queued, err = m.commitManagedAgentPromptQueueUnderControl(ctx, controller, inspector, source, target, expected, nowMS, authorize)
		return err
	})
	return queued, err
}

// commitAuthorizedAgentPromptQueueUnderControl retains the current settings
// gate through admission. The caller holds the host controller gate and must
// supply transaction-local Boss and target authority checks.
func (m *StableRuntimeManager) commitAuthorizedAgentPromptQueueUnderControl(ctx context.Context, settings *PartialSettingsOwner, controller agentPromptController, inspector agentPromptInspector, source, target string, expected runtimeipc.ForwardedRequest, nowMS func() uint64, authorize func(context.Context, *sql.Conn) error) ([]json.RawMessage, error) {
	var queued []json.RawMessage
	err := settings.withAgentPromptTools(func() error {
		var err error
		queued, err = m.commitManagedAgentPromptQueueUnderControl(ctx, controller, inspector, source, target, expected, nowMS, authorize)
		return err
	})
	return queued, err
}

// The caller holds controller's ingress gate. It must also fence current
// settings and Boss authority through commit; authorize only reads the DB.
func (m *StableRuntimeManager) commitManagedAgentPromptQueueUnderControl(ctx context.Context, controller agentPromptController, inspector agentPromptInspector, source, target string, expected runtimeipc.ForwardedRequest, nowMS func() uint64, authorize func(context.Context, *sql.Conn) error) ([]json.RawMessage, error) {
	if ctx == nil || m == nil || m.live == nil || m.live.db == nil || controller == nil || inspector == nil || nowMS == nil || authorize == nil {
		return nil, errors.New("agent prompt ingress is unavailable")
	}
	namespace, instance := controller.Identity()
	epoch := controller.Grant().Epoch
	observed, err := inspector.ServiceIngressInspect(ctx, epoch, expected.Session, expected.RequestID)
	if err != nil {
		return nil, err
	}
	if observed == nil || observed.Request.RequestID != expected.RequestID || observed.Request.Session != expected.Session || observed.Request.GrantID != expected.GrantID || observed.Request.Class != expected.Class || observed.Request.DeadlineMS != expected.DeadlineMS || !bytes.Equal(observed.Request.Subject, expected.Subject) {
		return nil, errors.New("agent prompt host evidence changed")
	}
	fields, err := strictFields(expected.Subject, "delivery")
	if err != nil {
		return nil, err
	}
	delivery, valid := agentPromptDelivery(fields)
	if !valid {
		return nil, errors.New("invalid agent prompt delivery")
	}
	if delivery == "steer" {
		return nil, errAgentPromptSteerRequired
	}
	var observedRecipient *ManagedStableAttachment
	var observedLink StableLink
	var pending runtimeipc.PendingRequestSet
	if delivery == "interrupt" {
		if !m.mu.TryLock() {
			return nil, errAgentPromptGateBusy
		}
		observedRecipient = m.attachments[target]
		m.mu.Unlock()
		if observedRecipient != nil {
			if !observedRecipient.mu.TryLock() {
				return nil, errAgentPromptGateBusy
			}
			attachment := observedRecipient.attachment
			if attachment == nil || !attachment.mu.TryLock() {
				observedRecipient.mu.Unlock()
				return nil, errAgentPromptGateBusy
			}
			observedLink = attachment.row
			attachment.mu.Unlock()
			observedRecipient.mu.Unlock()
			ref := runtimeipc.SessionRef{SessionID: observedLink.RuntimeSessionID, Generation: observedLink.Generation}
			pending, err = agentPromptPendingSnapshot(ctx, controller, epoch, ref)
			if err != nil {
				return nil, err
			}
		}
	}
	// The transaction revalidates this candidate against both locked owners.
	var targetRuntime string
	if source != target {
		err = m.live.db.QueryRowContext(ctx, `SELECT daemon_runtime_id FROM go_stable_daemon_routes WHERE task_id=?`, target).Scan(&targetRuntime)
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return nil, err
		}
	}
	var queued []json.RawMessage
	err = m.withAgentPromptOwners(ctx, source, target, func(sender, recipient *ManagedStableAttachment) error {
		if sender.owner != controller || sender.ingress == nil || sender.ingress.life == nil || sender.ingress.life.Err() != nil || sender.ingress.session != expected.Session || sender.attachment.needsAck || sender.attachment.gate.releasePending || sender.attachment.epoch != epoch || sender.attachment.row.Namespace != namespace || sender.attachment.row.RuntimeInstance != instance || sender.attachment.row.RuntimeSessionID != expected.Session.SessionID || sender.attachment.row.Generation != expected.Session.Generation {
			return errors.New("agent prompt source owner changed")
		}
		cert := &agentPromptRouteCertification{source: agentPromptRouteProof{link: sender.attachment.row, runtime: sender.ingressRuntime, epoch: epoch}}
		if delivery == "interrupt" {
			if recipient != observedRecipient {
				return errAgentPromptGateBusy
			}
			if recipient != nil {
				gate := recipient.attachment.gate
				ref := runtimeipc.SessionRef{SessionID: observedLink.RuntimeSessionID, Generation: observedLink.Generation}
				if recipient.attachment.row != observedLink || pending.RuntimeInstance != instance || pending.Session != ref || pending.Status != "live" || pending.OpenTurns == nil || pending.HighWater != observedLink.AppliedSeq {
					return errAgentPromptGateBusy
				}
				if len(pending.OpenTurns) != 0 {
					return errAgentPromptSteerRequired
				}
				if recipient.attachment.needsAck || gate.active != "" || len(gate.inherited) != 0 || len(gate.cancelling) != 0 || gate.releasePending || recipient.localHold || recipient.switchStopConfirmed {
					return errAgentPromptSteerRequired
				}
			}
			cert.interruptQueueAllowed = true
		}
		if recipient != nil && recipient != sender {
			if recipient.owner != controller {
				return errors.New("agent prompt target host requires reconciliation")
			}
			if recipient.attachment.needsAck || recipient.attachment.gate.releasePending {
				return errors.New("agent prompt target owner requires reconciliation")
			}
			if recipient.attachment.row.Namespace != namespace || recipient.attachment.row.RuntimeInstance != instance || recipient.attachment.epoch != epoch {
				return errors.New("agent prompt target owner changed")
			}
			cert.target = &agentPromptRouteProof{link: recipient.attachment.row, runtime: targetRuntime, epoch: epoch}
		}
		queued, err = m.live.commitCertifiedAgentPromptQueue(ctx, source, target, namespace, instance, epoch, nowMS, observed, authorize, cert)
		return err
	})
	return queued, err
}
