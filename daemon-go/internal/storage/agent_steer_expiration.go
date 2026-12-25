package storage

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

const agentSteerExpiredDetail = "agent prompt expired before steer dispatch"
const agentSteerExpiredOutcome = `{"outcome":"failed","detail":"agent prompt expired before steer dispatch"}`

func agentSteerExpirationHostDisposition(raw json.RawMessage) bool {
	fields, err := strictFields(raw, "state", "detail")
	var value map[string]json.RawMessage
	return err == nil && json.Unmarshal(raw, &value) == nil && len(value) == 2 && jsonString(fields["state"]) == "failed" && jsonString(fields["detail"]) == agentSteerExpiredDetail
}

// expirePreparedAgentSteerUnderControl only resolves an expired preparation.
// No provider send is legal before the durable phase changes to attempting.
// The host gate, both task gates and the SQLite reservation remain held until
// the host failure and its matching local receipt have both been confirmed.
func (m *StableRuntimeManager) expirePreparedAgentSteerUnderControl(ctx context.Context, controller *runtimeipc.SharedController, service *runtimeipc.Client, source, target string, request runtimeipc.ForwardedRequest) error {
	ctx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	namespace, instance := controller.Identity()
	epoch := controller.Grant().Epoch
	if uint64(time.Now().UnixMilli()) < request.DeadlineMS {
		return errors.New("agent steer preparation has not expired")
	}
	observed, err := service.ServiceIngressInspect(ctx, epoch, request.Session, request.RequestID)
	if err != nil {
		return err
	}
	if observed == nil || !observed.Forwarded || observed.Request.RequestID != request.RequestID || observed.Request.Session != request.Session || observed.Request.GrantID != request.GrantID || observed.Request.Class != request.Class || observed.Request.DeadlineMS != request.DeadlineMS || !bytes.Equal(observed.Request.Subject, request.Subject) {
		return errors.New("expired agent steer host request changed")
	}
	var disposition struct {
		State string `json:"state"`
	}
	if json.Unmarshal(observed.Disposition, &disposition) != nil || (disposition.State != "uncertain" && !agentSteerExpirationHostDisposition(observed.Disposition)) {
		return errors.New("expired agent steer host outcome changed")
	}
	var command string
	if err = m.live.db.QueryRowContext(ctx, `SELECT command_id FROM go_stable_agent_steer_intents WHERE request_id=? AND phase='prepared'`, request.RequestID).Scan(&command); err != nil {
		return err
	}
	stream, err := controller.OpenStream(ctx)
	if err != nil {
		return err
	}
	receipt, err := stream.Command(ctx, command)
	_ = stream.Close()
	if err != nil || receipt != nil {
		return errors.New("expired agent steer command requires reconciliation")
	}
	return m.withAgentPromptActiveOwners(ctx, source, target, func(sender, recipient *ManagedStableAttachment) error {
		if sender.owner != controller || recipient.owner != controller || sender.attachment.epoch != epoch || recipient.attachment.epoch != epoch || sender.ingress == nil || sender.ingress.life == nil || sender.ingress.life.Err() != nil || sender.ingress.session != request.Session {
			return errors.New("expired agent steer owner changed")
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
		recovered, err := loadAgentSteerForRequest(ctx, conn, source, target, namespace, instance, epoch, request)
		if err != nil || recovered == nil || recovered.phase != "prepared" || recovered.intent.Command != command || recovered.reported || recovered.settled {
			return errors.New("expired agent steer preparation changed")
		}
		sourceLink, targetLink := sender.attachment.row, recipient.attachment.row
		if sourceLink.Namespace != namespace || sourceLink.RuntimeInstance != instance || sourceLink.RuntimeSessionID != request.Session.SessionID || sourceLink.Generation != request.Session.Generation || targetLink.Namespace != namespace || targetLink.RuntimeInstance != instance || targetLink.RuntimeSessionID != recovered.intent.TargetSession.SessionID || targetLink.Generation != recovered.intent.TargetSession.Generation {
			return errors.New("expired agent steer route changed")
		}
		var sourceRuntime, targetRuntime string
		if err = conn.QueryRowContext(ctx, `SELECT daemon_runtime_id FROM go_stable_daemon_routes WHERE task_id=?`, source).Scan(&sourceRuntime); err != nil {
			return err
		}
		if sender.ingressRuntime != sourceRuntime {
			return errors.New("expired agent steer source runtime changed")
		}
		targetRuntime = sourceRuntime
		if source != target {
			if err = conn.QueryRowContext(ctx, `SELECT daemon_runtime_id FROM go_stable_daemon_routes WHERE task_id=?`, target).Scan(&targetRuntime); err != nil {
				return err
			}
		}
		cert := &agentPromptRouteCertification{source: agentPromptRouteProof{link: sourceLink, runtime: sourceRuntime, epoch: epoch}}
		if source != target {
			cert.target = &agentPromptRouteProof{link: targetLink, runtime: targetRuntime, epoch: epoch}
		}
		if err = cert.begin(ctx, conn, source, target); err != nil {
			return err
		}
		if !cert.sourceClean || !cert.targetClean {
			return errors.New("expired agent steer route is dirty")
		}
		if disposition.State == "uncertain" {
			record, e := service.ServiceResult(ctx, epoch, request.RequestID, json.RawMessage(agentSteerExpiredOutcome))
			if e != nil {
				return e
			}
			var result struct {
				Disposition json.RawMessage `json:"disposition"`
			}
			if json.Unmarshal(record, &result) != nil || !agentSteerExpirationHostDisposition(result.Disposition) {
				return errors.New("expired agent steer host did not confirm failure")
			}
		}
		confirmed, err := service.ServiceIngressInspect(ctx, epoch, request.Session, request.RequestID)
		if err != nil || confirmed == nil || confirmed.Request.RequestID != request.RequestID || confirmed.Request.Session != request.Session || confirmed.Request.GrantID != request.GrantID || confirmed.Request.Class != request.Class || confirmed.Request.DeadlineMS != request.DeadlineMS || !bytes.Equal(confirmed.Request.Subject, request.Subject) || !agentSteerExpirationHostDisposition(confirmed.Disposition) {
			return errors.New("expired agent steer host failure is not durable")
		}
		if _, err = conn.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_agent_steer_expirations (request_id TEXT PRIMARY KEY, command_id TEXT NOT NULL, delivery_id TEXT NOT NULL)`); err != nil {
			return err
		}
		if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_agent_steer_expirations(request_id,command_id,delivery_id) VALUES(?,?,?)`, request.RequestID, recovered.intent.Command, recovered.intent.Delivery); err != nil {
			return err
		}
		result, err := conn.ExecContext(ctx, `UPDATE stable_runtime_receipts SET outcome=? WHERE request_id=? AND session_id=? AND generation=? AND class=? AND outcome=?`, agentSteerExpiredOutcome, request.RequestID, source, int64(request.Session.Generation), request.Class, string(stableIngressPending))
		if err != nil {
			return err
		}
		if n, e := result.RowsAffected(); e != nil || n != 1 {
			return errors.New("expired agent steer receipt changed")
		}
		var after int64
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil || after-cert.before != 3 {
			return errors.New("expired agent steer had unexpected write effects")
		}
		if err = finishDaemonRouteWrite(ctx, conn, sourceLink, epoch, false); err != nil {
			return err
		}
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil || after-cert.before != 4 {
			return errors.New("expired agent steer route certification changed")
		}
		present, err := daemonRouteFencesPresent(ctx, conn)
		if err != nil || !present {
			return errors.New("expired agent steer route fences changed")
		}
		_, err = conn.ExecContext(ctx, `COMMIT`)
		return err
	})
}
