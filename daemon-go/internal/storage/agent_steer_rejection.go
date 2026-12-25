package storage

import (
	"context"
	"errors"
	"reflect"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// settleRejectedAgentSteerUnderControl records a definitive rejection and
// the same ack Rust returns when it enqueues a steer. No transcript message
// is written; publication of the rejection and host reporting follow later.
func (m *StableRuntimeManager) settleRejectedAgentSteerUnderControl(ctx context.Context, controller *runtimeipc.SharedController, intent agentSteerIntent) error {
	if ctx == nil || m == nil || m.live == nil || m.live.db == nil || controller == nil {
		return errors.New("agent steer rejection settlement is unavailable")
	}
	namespace, instance := controller.Identity()
	epoch := controller.Grant().Epoch
	if namespace != intent.Namespace || instance != intent.Instance || epoch != intent.Epoch {
		return errors.New("agent steer rejection host changed")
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
			return errors.New("agent steer rejection owner changed")
		}
		source, target := sender.attachment.row, recipient.attachment.row
		if source.Namespace != namespace || source.RuntimeInstance != instance || source.RuntimeSessionID != intent.Request.Session.SessionID || source.Generation != intent.Request.Session.Generation || target.Namespace != namespace || target.RuntimeInstance != instance || target.RuntimeSessionID != intent.TargetSession.SessionID || target.Generation != intent.TargetSession.Generation {
			return errors.New("agent steer rejection runtime changed")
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
		recovered, err := loadAgentSteerForRequest(ctx, conn, intent.Source, intent.Target, namespace, instance, epoch, intent.Request)
		if err != nil || recovered == nil || recovered.phase != "recorded" || recovered.settled || recovered.receipt == nil || !reflect.DeepEqual(recovered.intent, intent) {
			return errors.New("agent steer rejection identity changed")
		}
		fields, err := strictFields(recovered.receipt.Disposition, "state")
		if err != nil || jsonString(fields["state"]) != "rejected" {
			return errors.New("agent steer rejection is not definitive")
		}
		if _, err = conn.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_agent_steer_settlements (request_id TEXT PRIMARY KEY, command_id TEXT NOT NULL, delivery_id TEXT NOT NULL)`); err != nil {
			return err
		}
		if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_agent_steer_settlements(request_id,command_id,delivery_id) VALUES(?,?,?)`, intent.Request.RequestID, intent.Command, intent.Delivery); err != nil {
			return err
		}
		result, err := conn.ExecContext(ctx, `UPDATE stable_runtime_receipts SET outcome=? WHERE request_id=? AND session_id=? AND generation=? AND class=? AND outcome=?`, `{"outcome":"completed","result":{"type":"ack"}}`, intent.Request.RequestID, intent.Source, int64(intent.Request.Session.Generation), intent.Request.Class, string(stableIngressPending))
		if err != nil {
			return err
		}
		if count, e := result.RowsAffected(); e != nil || count != 1 {
			return errors.New("agent steer rejection receipt changed")
		}
		var after int64
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil {
			return err
		}
		want := int64(2)
		if cert.sourceClean {
			want++
		}
		if after-cert.before != want {
			return errors.New("agent steer rejection had unexpected write effects")
		}
		if cert.sourceClean {
			if err = finishDaemonRouteWrite(ctx, conn, cert.source.link, cert.source.epoch, false); err != nil {
				return err
			}
		}
		present, err := daemonRouteFencesPresent(ctx, conn)
		if err != nil || !present {
			return errors.New("agent steer route fences changed")
		}
		_, err = conn.ExecContext(ctx, `COMMIT`)
		return err
	})
}
