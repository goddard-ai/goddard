package storage

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"strconv"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// takeoverAgentSteerUnderControl transfers a forwarded or settled request without
// changing its phase or command. An attempted command is only queried later;
// the handoff itself never sends it. The caller holds the ingress gate.
func (m *StableRuntimeManager) takeoverAgentSteerUnderControl(ctx context.Context, controller *runtimeipc.SharedController, service *runtimeipc.Client, source, target string, request runtimeipc.ForwardedRequest) error {
	namespace, instance := controller.Identity()
	epoch := controller.Grant().Epoch
	observed, err := service.ServiceIngressInspect(ctx, epoch, request.Session, request.RequestID)
	if err != nil {
		return err
	}
	if observed == nil || !observed.Forwarded || observed.Request.RequestID != request.RequestID || observed.Request.Session != request.Session || observed.Request.GrantID != request.GrantID || observed.Request.Class != request.Class || observed.Request.DeadlineMS != request.DeadlineMS || !bytes.Equal(observed.Request.Subject, request.Subject) {
		return errors.New("agent steer takeover host request changed")
	}
	var disposition struct {
		State  string          `json:"state"`
		Result json.RawMessage `json:"result"`
	}
	if json.Unmarshal(observed.Disposition, &disposition) != nil || (disposition.State != "forwarded" && disposition.State != "uncertain" && (disposition.State != "completed" || validateAgentSteerHostResult(disposition.Result) != nil) && !agentSteerExpirationHostDisposition(observed.Disposition)) {
		return errors.New("agent steer takeover host outcome changed")
	}
	return m.withAgentPromptActiveOwners(ctx, source, target, func(sender, recipient *ManagedStableAttachment) error {
		if sender.owner != controller || recipient.owner != controller || sender.attachment.epoch != epoch || recipient.attachment.epoch != epoch || sender.ingress == nil || sender.ingress.life == nil || sender.ingress.life.Err() != nil || sender.ingress.session != request.Session {
			return errors.New("agent steer takeover owner changed")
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
		var oldText, admissionEpoch string
		if err = conn.QueryRowContext(ctx, `SELECT i.epoch,a.epoch FROM go_stable_agent_steer_intents i JOIN go_stable_agent_prompt_admissions a ON a.request_id=i.request_id WHERE i.request_id=?`, request.RequestID).Scan(&oldText, &admissionEpoch); err != nil {
			return err
		}
		old, err := strconv.ParseUint(oldText, 10, 64)
		if err != nil || old == 0 || strconv.FormatUint(old, 10) != oldText || admissionEpoch != oldText || old >= epoch || epoch-old > 1024 {
			return errors.New("agent steer takeover epoch changed")
		}
		recovered, err := loadAgentSteerForRequest(ctx, conn, source, target, namespace, instance, old, request)
		if err != nil || recovered == nil || recovered.reported || (disposition.State == "completed" && !recovered.settled) || (disposition.State == "failed" && recovered.phase != "prepared") {
			return errors.New("agent steer takeover settlement requires reconciliation")
		}
		if recovered.phase == "prepared" {
			now := uint64(time.Now().UnixMilli())
			if disposition.State == "forwarded" && (observed.GrantAuthorized == nil || !*observed.GrantAuthorized || observed.GrantExpiresAtMS == nil || now >= *observed.GrantExpiresAtMS || now >= request.DeadlineMS) {
				return errors.New("agent steer takeover grant is unavailable")
			}
			if disposition.State != "forwarded" && now < request.DeadlineMS {
				return errors.New("agent steer preparation has not expired")
			}
		}
		sourceLink, targetLink := sender.attachment.row, recipient.attachment.row
		if sourceLink.Namespace != namespace || sourceLink.RuntimeInstance != instance || sourceLink.RuntimeSessionID != request.Session.SessionID || sourceLink.Generation != request.Session.Generation || targetLink.Namespace != namespace || targetLink.RuntimeInstance != instance || targetLink.RuntimeSessionID != recovered.intent.TargetSession.SessionID || targetLink.Generation != recovered.intent.TargetSession.Generation {
			return errors.New("agent steer takeover route changed")
		}
		var sourceRuntime, targetRuntime string
		if err = conn.QueryRowContext(ctx, `SELECT daemon_runtime_id FROM go_stable_daemon_routes WHERE task_id=?`, source).Scan(&sourceRuntime); err != nil {
			return err
		}
		if sender.ingressRuntime != sourceRuntime {
			return errors.New("agent steer takeover source runtime changed")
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
			return errors.New("agent steer takeover route is dirty")
		}
		for next := old + 1; ; next++ {
			var valid bool
			err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_agent_steer_route_claims WHERE request_id=? AND prior_epoch=? AND claimed_epoch=? AND source_task=? AND target_task=? AND namespace=? AND runtime_instance=? AND source_session=? AND source_generation=? AND target_session=? AND target_generation=? AND source_runtime_id=? AND target_runtime_id=?)`, request.RequestID, strconv.FormatUint(next-1, 10), strconv.FormatUint(next, 10), source, target, namespace, instance, request.Session.SessionID, int64(request.Session.Generation), recovered.intent.TargetSession.SessionID, int64(recovered.intent.TargetSession.Generation), sourceRuntime, targetRuntime).Scan(&valid)
			if err != nil || !valid {
				return errors.New("agent steer takeover route claim is missing or changed")
			}
			if next == epoch {
				break
			}
		}
		for _, table := range []string{"go_stable_agent_steer_intents", "go_stable_agent_prompt_admissions"} {
			result, e := conn.ExecContext(ctx, `UPDATE `+table+` SET epoch=? WHERE request_id=? AND epoch=?`, strconv.FormatUint(epoch, 10), request.RequestID, oldText)
			if e != nil {
				return e
			}
			if n, e := result.RowsAffected(); e != nil || n != 1 {
				return errors.New("agent steer takeover ownership changed")
			}
		}
		var after int64
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil || after-cert.before != 2 {
			return errors.New("agent steer takeover had unexpected write effects")
		}
		present, err := daemonRouteFencesPresent(ctx, conn)
		if err != nil || !present {
			return errors.New("agent steer takeover route fences changed")
		}
		_, err = conn.ExecContext(ctx, `COMMIT`)
		return err
	})
}
