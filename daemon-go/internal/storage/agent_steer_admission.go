package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"
	"strconv"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// prepareCertifiedAgentSteer atomically records an authenticated ingress and
// the exact prepared steer. The caller holds the host ingress gate, both task
// lifecycle gates, the settings/Boss gates, and the sender metadata reservation;
// it must freshly inspect the host request and target's open turn before this
// call and retain those gates until commit. authorize only reads transaction-
// local authority. This does not dispatch or report success to the host.
func prepareCertifiedAgentSteer(ctx context.Context, db *sql.DB, intent agentSteerIntent, observed *runtimeipc.InspectedIngress, nowMS func() uint64, authorize func(context.Context, *sql.Conn) error, cert *agentPromptRouteCertification, advance ...agentSteerFenceAdvance) error {
	if ctx == nil || db == nil || observed == nil || nowMS == nil || authorize == nil || cert == nil || len(advance) > 1 || !observed.Forwarded || observed.GrantAuthorized == nil || !*observed.GrantAuthorized || observed.GrantExpiresAtMS == nil {
		return errAgentPromptIngressUncertain
	}
	r := observed.Request
	if r.RequestID != intent.Request.RequestID || r.Session != intent.Request.Session || r.GrantID != intent.Request.GrantID || r.Class != intent.Request.Class || r.DeadlineMS != intent.Request.DeadlineMS || !bytes.Equal(r.Subject, intent.Request.Subject) {
		return errAgentPromptIngressUncertain
	}
	var disposition struct {
		State string `json:"state"`
	}
	if json.Unmarshal(observed.Disposition, &disposition) != nil || disposition.State != "forwarded" {
		return errAgentPromptIngressUncertain
	}
	if cert.source.link.SessionID != intent.Source || cert.source.link.Namespace != intent.Namespace || cert.source.link.RuntimeInstance != intent.Instance || cert.source.link.RuntimeSessionID != r.Session.SessionID || cert.source.link.Generation != r.Session.Generation || cert.source.epoch != intent.Epoch {
		return errAgentPromptIngressUncertain
	}
	target := &cert.source
	if intent.Source != intent.Target {
		if cert.target == nil {
			return errAgentPromptIngressUncertain
		}
		target = cert.target
	}
	if target.link.SessionID != intent.Target || target.link.Namespace != intent.Namespace || target.link.RuntimeInstance != intent.Instance || target.link.RuntimeSessionID != intent.TargetSession.SessionID || target.link.Generation != intent.TargetSession.Generation || target.epoch != intent.Epoch {
		return errAgentPromptIngressUncertain
	}
	initial := nowMS()
	if initial/1000 > math.MaxInt64 || initial >= r.DeadlineMS || initial >= *observed.GrantExpiresAtMS {
		return errAgentPromptIngressUncertain
	}
	conn, err := db.Conn(ctx)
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
	if err = authorize(ctx, conn); err != nil {
		return err
	}
	cert.steerGuardWrites = 0
	if err = insertAgentSteerIntent(ctx, conn, intent); err != nil {
		return err
	}
	if _, err = conn.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_agent_prompt_admissions (request_id TEXT PRIMARY KEY, source_task TEXT NOT NULL, target_task TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, grant_id TEXT NOT NULL, class TEXT NOT NULL, subject_json TEXT NOT NULL, deadline_ms TEXT NOT NULL, namespace TEXT NOT NULL, runtime_instance TEXT NOT NULL, epoch TEXT NOT NULL)`); err != nil {
		return err
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_agent_prompt_admissions(request_id,source_task,target_task,runtime_session_id,generation,grant_id,class,subject_json,deadline_ms,namespace,runtime_instance,epoch) VALUES (?,?,?,?,?,?,?,?,?,?,?,?)`, r.RequestID, intent.Source, intent.Target, r.Session.SessionID, int64(r.Session.Generation), r.GrantID, r.Class, string(r.Subject), strconv.FormatUint(r.DeadlineMS, 10), intent.Namespace, intent.Instance, strconv.FormatUint(intent.Epoch, 10)); err != nil {
		return err
	}
	if _, err = conn.ExecContext(ctx, `INSERT INTO stable_runtime_receipts (request_id,session_id,generation,class,outcome,recorded_at) VALUES (?,?,?,?,?,?)`, r.RequestID, intent.Source, int64(r.Session.Generation), r.Class, string(stableIngressPending), int64(initial/1000)); err != nil {
		return err
	}
	action, err := runtimeipc.SteerAction(intent.Delivery, intent.Turn, intent.Input)
	if err != nil {
		return err
	}
	var bound bool
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_agent_steer_intents i
JOIN go_stable_agent_prompt_admissions a ON a.request_id=i.request_id
JOIN stable_runtime_receipts r ON r.request_id=i.request_id
WHERE i.request_id=? AND i.command_id=? AND i.delivery_id=? AND i.source_task=? AND i.target_task=? AND i.namespace=? AND i.runtime_instance=? AND i.source_session=? AND i.source_generation=? AND i.grant_id=? AND i.class=? AND i.subject_json=? AND i.deadline_ms=? AND i.target_session=? AND i.target_generation=? AND i.turn_id=? AND i.product_turn_id IS NULL AND i.action_json=? AND i.epoch=? AND i.phase='prepared' AND i.receipt_json IS NULL
AND a.source_task=i.source_task AND a.target_task=i.target_task AND a.runtime_session_id=i.source_session AND a.generation=i.source_generation AND a.grant_id=i.grant_id AND a.class=i.class AND a.subject_json=i.subject_json AND a.deadline_ms=i.deadline_ms AND a.namespace=i.namespace AND a.runtime_instance=i.runtime_instance AND a.epoch=i.epoch
AND r.session_id=i.source_task AND r.generation=i.source_generation AND r.class=i.class AND r.outcome=? AND r.recorded_at=?)`, r.RequestID, intent.Command, intent.Delivery, intent.Source, intent.Target, intent.Namespace, intent.Instance, r.Session.SessionID, int64(r.Session.Generation), r.GrantID, r.Class, string(r.Subject), strconv.FormatUint(r.DeadlineMS, 10), intent.TargetSession.SessionID, int64(intent.TargetSession.Generation), intent.Turn, string(action), strconv.FormatUint(intent.Epoch, 10), string(stableIngressPending), int64(initial/1000)).Scan(&bound); err != nil {
		return err
	}
	if !bound {
		return errors.New("agent steer admission identity changed")
	}
	last := nowMS()
	if last < initial || last >= r.DeadlineMS || last >= *observed.GrantExpiresAtMS {
		return errAgentPromptIngressUncertain
	}
	if len(advance) == 1 && advance[0] != nil {
		var before, after int64
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&before); err != nil {
			return err
		}
		if err = advance[0](ctx, conn, intent.Request.RequestID); err != nil {
			return err
		}
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil || after-before != 2 {
			return errors.New("agent steer compatibility advance had unexpected write effects")
		}
		cert.steerGuardWrites = 2
		final := nowMS()
		if final < last || final >= r.DeadlineMS || final >= *observed.GrantExpiresAtMS {
			return errAgentPromptIngressUncertain
		}
	}
	if err = cert.finishSteerAdmission(ctx, conn); err != nil {
		return err
	}
	_, err = conn.ExecContext(ctx, `COMMIT`)
	return err
}

// Unlike queued delivery, preparation changes no target session row; only the
// source receipt dirties a clean route. Unexpected trigger writes abort.
func (c *agentPromptRouteCertification) finishSteerAdmission(ctx context.Context, conn *sql.Conn) error {
	var after int64
	if err := conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil {
		return err
	}
	want := int64(3) + c.steerGuardWrites
	if c.sourceClean {
		want++
	}
	if after-c.before != want {
		return errors.New("agent steer admission had unexpected write effects")
	}
	present, err := daemonRouteFencesPresent(ctx, conn)
	if err != nil || !present {
		return errors.New("agent steer route fences changed")
	}
	if c.sourceClean {
		if err = finishDaemonRouteWrite(ctx, conn, c.source.link, c.source.epoch, false); err != nil {
			return err
		}
		var final int64
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&final); err != nil || final-after != 1 {
			return errors.New("agent steer certification had unexpected write effects")
		}
	}
	return nil
}
