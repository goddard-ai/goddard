package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

type bossPromptReportService interface {
	agentPromptInspector
	ServiceResult(context.Context, uint64, string, json.RawMessage) (json.RawMessage, error)
}

// ExperimentalReportManagedBossPromptUnderControl reports an already
// committed ticket receipt. The caller holds controller's ingress gate; this
// method revalidates the selected owner and receipt but does not schedule.
func (m *StableRuntimeManager) ExperimentalReportManagedBossPromptUnderControl(ctx context.Context, controller *runtimeipc.SharedController, service *runtimeipc.Client, source, target string, request runtimeipc.ForwardedRequest) error {
	if controller == nil || service == nil {
		return errors.New("Boss prompt reporting is unavailable")
	}
	return m.reportManagedBossPromptUnderControl(ctx, controller, service, source, target, request)
}

// reportManagedBossPromptUnderControl reports a previously committed result;
// it never admits or schedules a prompt. The caller holds controller's ingress
// gate. The manager selects the live owner under try-locked lifecycle gates,
// then releases those gates before host I/O, retaining the SQLite reservation
// and controller gate. As with other selected ingress effects, detachment may
// happen after selection without cancelling the already-committed result.
func (m *StableRuntimeManager) reportManagedBossPromptUnderControl(ctx context.Context, controller agentPromptController, service bossPromptReportService, source, target string, request runtimeipc.ForwardedRequest) error {
	if ctx == nil || m == nil || m.live == nil || m.live.db == nil || controller == nil || service == nil {
		return errors.New("Boss prompt reporting is unavailable")
	}
	ctx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	namespace, instance := controller.Identity()
	epoch := controller.Grant().Epoch
	observed, err := service.ServiceIngressInspect(ctx, epoch, request.Session, request.RequestID)
	if err != nil || observed == nil {
		return errors.New("Boss prompt host evidence is unavailable")
	}
	conn, err := m.live.db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, `BEGIN IMMEDIATE`); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), `ROLLBACK`)
	var outcome json.RawMessage
	err = m.withAgentPromptOwners(ctx, source, target, func(sender, _ *ManagedStableAttachment) error {
		if sender.owner != controller || sender.ingress == nil || sender.ingress.life == nil || sender.ingress.life.Err() != nil || sender.ingress.session != request.Session || sender.attachment.needsAck || sender.attachment.gate.releasePending || sender.attachment.epoch != epoch || sender.attachment.row.Namespace != namespace || sender.attachment.row.RuntimeInstance != instance || sender.attachment.row.RuntimeSessionID != request.Session.SessionID || sender.attachment.row.Generation != request.Session.Generation {
			return errors.New("Boss prompt source owner changed")
		}
		var err error
		outcome, err = ExperimentalBossPromptReceiptForReport(ctx, conn, sender.attachment.row, sender.ingressRuntime, epoch, request, observed, func(context.Context, *sql.Conn) error { return nil })
		return err
	})
	if err != nil {
		return err
	}
	disposition, err := strictFields(observed.Disposition, "state", "result")
	if err != nil {
		return errAgentPromptIngressUncertain
	}
	if jsonString(disposition["state"]) == "completed" {
		return nil
	}
	record, err := service.ServiceResult(ctx, epoch, request.RequestID, outcome)
	if err != nil {
		return err
	}
	fields, err := strictFields(record, "requestId", "disposition")
	if err != nil || jsonString(fields["requestId"]) != request.RequestID {
		return errAgentPromptIngressUncertain
	}
	result, err := strictFields(fields["disposition"], "state", "result")
	if err != nil || jsonString(result["state"]) != "completed" || validateAgentSteerHostResult(result["result"]) != nil {
		return errAgentPromptIngressUncertain
	}
	confirmed, err := service.ServiceIngressInspect(ctx, epoch, request.Session, request.RequestID)
	if err != nil || confirmed == nil || !confirmed.Forwarded || confirmed.Request.RequestID != request.RequestID || confirmed.Request.Session != request.Session || confirmed.Request.GrantID != request.GrantID || confirmed.Request.Class != request.Class || confirmed.Request.DeadlineMS != request.DeadlineMS || !bytes.Equal(confirmed.Request.Subject, request.Subject) {
		return errAgentPromptIngressUncertain
	}
	result, err = strictFields(confirmed.Disposition, "state", "result")
	if err != nil || jsonString(result["state"]) != "completed" || validateAgentSteerHostResult(result["result"]) != nil {
		return errAgentPromptIngressUncertain
	}
	return nil
}
