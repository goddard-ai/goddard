package storage

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// RuntimeHost::attribute_turn_end only advances an accepted Steer command
// to completed or cancelled. The terminal event of the turn alone says
// nothing about delivery. Check the original command's own receipt.
func steerDeliveryState(raw json.RawMessage) string {
	fields, err := strictFields(raw, "state", "outcome", "eventSequence", "code", "detail", "stage")
	if err != nil {
		return ""
	}
	switch jsonString(fields["state"]) {
	case "providerAccepted":
		if len(fields) == 1 {
			return "providerAccepted"
		}
	case "rejected":
		// Expired host history returns a stale rejection even for a
		// command that ran. It cannot establish non-delivery.
		if jsonString(fields["code"]) != "stale" && validRuntimeWarning(fields) {
			return "rejected"
		}
	case "terminal":
		outcome, err := strictFields(fields["outcome"], "kind")
		var sequence uint64
		if err == nil && len(fields) == 3 && oneOf(jsonString(outcome["kind"]), "completed", "cancelled") && json.Unmarshal(fields["eventSequence"], &sequence) == nil && sequence > 0 {
			return "providerAccepted"
		}
	}
	return ""
}

// recordManagedAgentSteerReceipt records host evidence after a committed
// attempt. The caller obtained the receipt from this controller's host; this
// method reacquires the controller and both task gates before writing. It does
// not project a transcript or acknowledge the original ingress.
func (m *StableRuntimeManager) recordManagedAgentSteerReceipt(ctx context.Context, controller *runtimeipc.SharedController, intent agentSteerIntent, receipt runtimeipc.CommandReceipt) error {
	if ctx == nil || m == nil || m.live == nil || m.live.db == nil || controller == nil {
		return errors.New("agent steer receipt coordination is unavailable")
	}
	return controller.WithIngressControl(ctx, func() error {
		return m.recordManagedAgentSteerReceiptUnderControl(ctx, controller, intent, receipt)
	})
}

// recoverManagedAgentSteerReceipt only observes the original command. A
// missing receipt, a lost connection, or a changed controller epoch never
// authorizes sending the action again. Replacement-epoch recovery needs its
// own ownership handoff and is deliberately not inferred here.
func (m *StableRuntimeManager) recoverManagedAgentSteerReceipt(ctx context.Context, controller *runtimeipc.SharedController, intent agentSteerIntent) error {
	if ctx == nil || m == nil || m.live == nil || m.live.db == nil || controller == nil {
		return errors.New("agent steer receipt recovery is unavailable")
	}
	return controller.WithIngressControl(ctx, func() error {
		return m.recoverManagedAgentSteerReceiptUnderControl(ctx, controller, intent)
	})
}

func (m *StableRuntimeManager) recoverManagedAgentSteerReceiptUnderControl(ctx context.Context, controller *runtimeipc.SharedController, intent agentSteerIntent) error {
	namespace, instance := controller.Identity()
	if namespace != intent.Namespace || instance != intent.Instance || controller.Grant().Epoch != intent.Epoch {
		return errors.New("agent steer recovery host changed")
	}
	stream, err := controller.OpenStream(ctx)
	if err != nil {
		return &runtimeipc.CommandOutcomeUnknown{CommandID: intent.Command, Cause: err}
	}
	defer stream.Close()
	receipt, err := stream.Command(ctx, intent.Command)
	if err != nil {
		return &runtimeipc.CommandOutcomeUnknown{CommandID: intent.Command, Cause: err}
	}
	if receipt == nil {
		return &runtimeipc.CommandOutcomeUnknown{CommandID: intent.Command, Cause: errors.New("runtime command receipt is unavailable")}
	}
	return m.recordManagedAgentSteerReceiptUnderControl(ctx, controller, intent, *receipt)
}

// The controller ingress gate remains held across receipt observation and
// the write, which separately validates both current route owners.
func (m *StableRuntimeManager) recordManagedAgentSteerReceiptUnderControl(ctx context.Context, controller *runtimeipc.SharedController, intent agentSteerIntent, receipt runtimeipc.CommandReceipt) error {
	namespace, instance := controller.Identity()
	epoch := controller.Grant().Epoch
	if namespace != intent.Namespace || instance != intent.Instance || epoch != intent.Epoch || receipt.CommandID != intent.Command {
		return errors.New("agent steer receipt host changed")
	}
	// The durable delivery ledger and rollback readers track acceptance,
	// independently of how the enclosing turn later finished.
	state := steerDeliveryState(receipt.Disposition)
	if state == "" {
		return &runtimeipc.CommandOutcomeUnknown{CommandID: intent.Command, Cause: errors.New("steer delivery not confirmed")}
	}
	if state == "providerAccepted" {
		receipt.Disposition = json.RawMessage(`{"state":"providerAccepted"}`)
	}
	var sourceRuntime, targetRuntime string
	if err := m.live.db.QueryRowContext(ctx, `SELECT daemon_runtime_id FROM go_stable_daemon_routes WHERE task_id=?`, intent.Source).Scan(&sourceRuntime); err != nil {
		return err
	}
	if intent.Source != intent.Target {
		if err := m.live.db.QueryRowContext(ctx, `SELECT daemon_runtime_id FROM go_stable_daemon_routes WHERE task_id=?`, intent.Target).Scan(&targetRuntime); err != nil {
			return err
		}
	}
	return m.withAgentPromptOwners(ctx, intent.Source, intent.Target, func(sender, recipient *ManagedStableAttachment) error {
		if sender.owner != controller || recipient == nil || recipient.owner != controller || sender.attachment.epoch != epoch || recipient.attachment.epoch != epoch {
			return errors.New("agent steer receipt owner changed")
		}
		source, target := sender.attachment.row, recipient.attachment.row
		if source.Namespace != namespace || source.RuntimeInstance != instance || source.RuntimeSessionID != intent.Request.Session.SessionID || source.Generation != intent.Request.Session.Generation || target.Namespace != namespace || target.RuntimeInstance != instance || target.RuntimeSessionID != intent.TargetSession.SessionID || target.Generation != intent.TargetSession.Generation {
			return errors.New("agent steer receipt runtime changed")
		}
		cert := &agentPromptRouteCertification{source: agentPromptRouteProof{link: source, runtime: sourceRuntime, epoch: epoch}}
		if intent.Source != intent.Target {
			cert.target = &agentPromptRouteProof{link: target, runtime: targetRuntime, epoch: epoch}
		}
		if !m.live.writeMu.TryLock() {
			return errAgentPromptGateBusy
		}
		defer m.live.writeMu.Unlock()
		conn, err := m.live.db.Conn(ctx)
		if err != nil {
			return err
		}
		defer conn.Close()
		if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
			return err
		}
		defer conn.ExecContext(context.Background(), `ROLLBACK`)
		if err = cert.begin(ctx, conn, intent.Source, intent.Target); err != nil {
			return err
		}
		outcome, found, err := readStableAgentPromptReceipt(ctx, conn, intent.Source, intent.Request.Session, intent.Request, namespace, instance)
		if err != nil {
			return err
		}
		if !found || !bytes.Equal(outcome, stableIngressPending) {
			return errors.New("agent steer ingress receipt changed")
		}
		if err = recordAgentSteerReceipt(ctx, conn, intent, receipt); err != nil {
			return err
		}
		var after int64
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil {
			return err
		}
		if after-cert.before != 1 {
			return errors.New("agent steer receipt had unexpected write effects")
		}
		present, err := daemonRouteFencesPresent(ctx, conn)
		if err != nil || !present {
			return errors.New("agent steer route fences changed")
		}
		_, err = conn.ExecContext(ctx, `COMMIT`)
		return err
	})
}
