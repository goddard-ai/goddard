package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// beginCertifiedAgentSteerAttempt binds the open runtime turn to the running
// product turn and records the one-way attempt before host contact. The caller
// holds both lifecycle gates, settings/Boss authority, task metadata
// reservations and the source host ingress gate, and freshly observes both
// the forwarded request and target open turn. A committed attempt may only be
// reconciled using its original command identity; it must never be reissued as
// new work.
func beginCertifiedAgentSteerAttempt(ctx context.Context, db *sql.DB, intent agentSteerIntent, observed *runtimeipc.InspectedIngress, nowMS func() uint64, authorize func(context.Context, *sql.Conn) error, cert *agentPromptRouteCertification) error {
	if ctx == nil || db == nil || observed == nil || nowMS == nil || authorize == nil || cert == nil || !observed.Forwarded || observed.GrantAuthorized == nil || !*observed.GrantAuthorized || observed.GrantExpiresAtMS == nil {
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
	product, err := wireuuid.Normalize(intent.ProductTurn)
	if err != nil || product != intent.ProductTurn || product == "00000000-0000-0000-0000-000000000000" {
		return errors.New("invalid agent steer product turn")
	}
	initial := nowMS()
	if initial >= r.DeadlineMS || initial >= *observed.GrantExpiresAtMS {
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
	outcome, found, err := readStableAgentPromptReceipt(ctx, conn, intent.Source, r.Session, r, intent.Namespace, intent.Instance)
	if err != nil {
		return err
	}
	if !found || !bytes.Equal(outcome, stableIngressPending) {
		return errors.New("agent steer ingress receipt changed")
	}
	var mapped string
	err = conn.QueryRowContext(ctx, `SELECT product_turn_id FROM go_stable_runtime_turn_products WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=? AND runtime_turn_id=?`, intent.Target, intent.Instance, intent.TargetSession.SessionID, int64(intent.TargetSession.Generation), intent.Turn).Scan(&mapped)
	if err != nil || mapped != product {
		return errors.New("agent steer product turn mapping changed")
	}
	settled, err := loadStableSettledTurns(ctx, conn, target.link)
	if err != nil {
		return err
	}
	if settled[intent.Turn] {
		return errors.New("agent steer runtime turn is already settled")
	}
	var raw string
	if err = conn.QueryRowContext(ctx, `SELECT data FROM session_details WHERE session_id=?`, intent.Target).Scan(&raw); err != nil {
		return err
	}
	fields, err := strictFields([]byte(raw), "turns")
	var turns []map[string]json.RawMessage
	if err != nil || json.Unmarshal(fields["turns"], &turns) != nil || len(turns) == 0 || jsonString(turns[len(turns)-1]["id"]) != product || jsonString(turns[len(turns)-1]["status"]) != "running" {
		return errors.New("agent steer product turn is not running")
	}
	if err = beginAgentSteerAttempt(ctx, conn, intent); err != nil {
		return err
	}
	var after int64
	if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil {
		return err
	}
	if after-cert.before != 1 {
		return errors.New("agent steer attempt had unexpected write effects")
	}
	present, err := daemonRouteFencesPresent(ctx, conn)
	if err != nil || !present {
		return errors.New("agent steer route fences changed")
	}
	last := nowMS()
	if last < initial || last >= r.DeadlineMS || last >= *observed.GrantExpiresAtMS {
		return errAgentPromptIngressUncertain
	}
	_, err = conn.ExecContext(ctx, `COMMIT`)
	return err
}
