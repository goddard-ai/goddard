package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"strconv"

	"github.com/goddard-ai/goddard/daemon-go/internal/renamecard"
	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func renameIngressAuthority(ctx context.Context, requestID string, subject json.RawMessage, epoch uint64) (runtimeipc.IngressAuthority, bool) {
	a, ok := runtimeipc.IngressAuthorityFromContext(ctx)
	if !ok || epoch == 0 || a.Epoch != epoch || a.Namespace == "" || a.Request.RequestID != requestID || !a.Request.DeferredExecution || a.Request.DeferredOwnerEpoch != epoch || a.Request.Session.Generation > math.MaxInt64 || !bytes.Equal(a.Request.Subject, subject) {
		return runtimeipc.IngressAuthority{}, false
	}
	instance, err := wireuuid.Normalize(a.Instance)
	if err != nil || instance != a.Instance {
		return runtimeipc.IngressAuthority{}, false
	}
	return a, true
}

// reserveStableRenameIngress certifies only the admission transaction. The
// pending receipt is never evidence that a card was published or approved.
// A replacement may restore the route but must leave this effect uncertain.
func reserveStableRenameIngress(ctx context.Context, db *sql.DB, task string, session runtimeipc.SessionRef, request runtimeipc.ForwardedRequest, now uint64, execute func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage, namespace, instance, epochText string) (bool, json.RawMessage) {
	uncertain := func() json.RawMessage {
		return ingressOutcome("uncertain", "execution acceptance could not be persisted")
	}
	taskID, e1 := wireuuid.Normalize(task)
	sessionID, e2 := wireuuid.Normalize(session.SessionID)
	requestSession, e3 := wireuuid.Normalize(request.Session.SessionID)
	requestID, e4 := wireuuid.Normalize(request.RequestID)
	hostID, e5 := wireuuid.Normalize(instance)
	epoch, e6 := strconv.ParseUint(epochText, 10, 64)
	if db == nil || execute == nil || e1 != nil || e2 != nil || e3 != nil || e4 != nil || e5 != nil || e6 != nil || taskID != task || sessionID != session.SessionID || requestSession != sessionID || requestID != request.RequestID || hostID != instance || namespace == "" || epoch == 0 || strconv.FormatUint(epoch, 10) != epochText || request.Session.Generation != session.Generation || session.Generation > math.MaxInt64 || now > math.MaxInt64 || (request.Class != "cli" && request.Class != "mcp" && request.Class != "callback") {
		return false, ingressOutcome("failed", "ingress session binding mismatch")
	}
	if outcome, found, err := readStableIngressReceipt(ctx, db, task, session, request, now, namespace, instance); err != nil {
		return false, uncertain()
	} else if found {
		return false, outcome
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		return false, uncertain()
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return false, uncertain()
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	row, err := LoadStableLink(ctx, conn, task)
	if err != nil {
		return false, uncertain()
	}
	clean := false
	if row != nil && row.Status == "live" && row.Namespace == namespace && row.RuntimeInstance == instance && row.RuntimeSessionID == sessionID && row.Generation == session.Generation {
		clean, err = daemonRouteCleanAtWriteStart(ctx, conn, *row, epoch, false)
		if err != nil {
			return false, uncertain()
		}
	}
	for _, schema := range []string{
		`CREATE TABLE IF NOT EXISTS go_stable_ask_admissions (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, grant_id TEXT NOT NULL, class TEXT NOT NULL, subject_json TEXT NOT NULL, deadline_ms TEXT NOT NULL)`,
		`CREATE TABLE IF NOT EXISTS go_stable_ask_hosts (request_id TEXT PRIMARY KEY, namespace TEXT NOT NULL, runtime_instance TEXT NOT NULL)`,
		`CREATE TABLE IF NOT EXISTS go_stable_ask_owners (request_id TEXT PRIMARY KEY, epoch TEXT NOT NULL)`,
	} {
		if _, err = conn.ExecContext(ctx, schema); err != nil {
			return false, uncertain()
		}
	}
	var before int64
	if clean {
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&before); err != nil {
			return false, uncertain()
		}
	}
	result, err := conn.ExecContext(ctx, `INSERT INTO stable_runtime_receipts (request_id,session_id,generation,class,outcome,recorded_at) VALUES (?,?,?,?,?,?) ON CONFLICT(request_id) DO NOTHING`, requestID, task, int64(session.Generation), request.Class, string(stableIngressPending), int64(now))
	if err != nil {
		return false, uncertain()
	}
	count, err := result.RowsAffected()
	if err != nil {
		return false, uncertain()
	}
	if count != 1 {
		_, _ = conn.ExecContext(ctx, "ROLLBACK")
		_ = conn.Close()
		outcome, found, err := readStableIngressReceipt(ctx, db, task, session, request, now, namespace, instance)
		if err != nil || !found {
			return false, uncertain()
		}
		return false, outcome
	}
	for _, entry := range []struct {
		query string
		args  []any
	}{
		{`INSERT INTO go_stable_ask_admissions VALUES (?,?,?,?,?,?,?,?)`, []any{requestID, task, sessionID, int64(session.Generation), request.GrantID, request.Class, string(request.Subject), strconv.FormatUint(request.DeadlineMS, 10)}},
		{`INSERT INTO go_stable_ask_hosts VALUES (?,?,?)`, []any{requestID, namespace, instance}},
		{`INSERT INTO go_stable_ask_owners VALUES (?,?)`, []any{requestID, epochText}},
	} {
		if _, err = conn.ExecContext(ctx, entry.query, entry.args...); err != nil {
			return false, uncertain()
		}
	}
	if clean {
		var after int64
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil {
			return false, uncertain()
		}
		// One receipt, its route-dirtying trigger, and three identity rows.
		if after-before != 5 {
			clean = false
			if _, err = conn.ExecContext(ctx, `UPDATE go_stable_daemon_routes SET state='dirty' WHERE task_id=? AND state='active'`, task); err != nil {
				return false, uncertain()
			}
		}
	}
	if clean {
		var beforeFinish int64
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&beforeFinish); err != nil {
			return false, uncertain()
		}
		if err = finishDaemonRouteWrite(ctx, conn, *row, epoch, false); err != nil {
			return false, uncertain()
		}
		var afterFinish int64
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&afterFinish); err != nil || afterFinish-beforeFinish != 1 {
			return false, uncertain()
		}
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		return false, uncertain()
	}
	return true, nil
}

// completeStableRenameIngress certifies the receipt only if the route was
// already clean and the exact owner still holds it. A dirty route stays dirty.
func completeStableRenameIngress(ctx context.Context, db *sql.DB, task string, session runtimeipc.SessionRef, request runtimeipc.ForwardedRequest, outcome json.RawMessage) json.RawMessage {
	pending := func() json.RawMessage { return append(json.RawMessage(nil), stableIngressPending...) }
	if db == nil || request.DeferredOwnerEpoch == 0 || !validIngressOutcome(outcome) {
		return pending()
	}
	authority, ok := renameIngressAuthority(ctx, request.RequestID, request.Subject, request.DeferredOwnerEpoch)
	if !ok || authority.Request.Session != session || authority.Request.GrantID != request.GrantID || authority.Request.Class != request.Class || authority.Request.DeadlineMS != request.DeadlineMS {
		return pending()
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		return pending()
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return pending()
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	if runtimeipc.IngressRecoveryFromContext(ctx) != nil {
		outcome, err = validateRecoveredRenameOutcome(ctx, conn, task, authority, outcome)
		if err != nil {
			return pending()
		}
	}
	row, err := LoadStableLink(ctx, conn, task)
	if err != nil || row == nil || row.Status != "live" || row.RuntimeSessionID != session.SessionID || row.Generation != session.Generation {
		return pending()
	}
	clean, err := daemonRouteCleanAtWriteStart(ctx, conn, *row, request.DeferredOwnerEpoch, false)
	if err != nil {
		return pending()
	}
	var before int64
	if clean {
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&before); err != nil {
			return pending()
		}
	}
	epoch := strconv.FormatUint(request.DeferredOwnerEpoch, 10)
	result, err := conn.ExecContext(ctx, `UPDATE stable_runtime_receipts SET outcome=? WHERE request_id=? AND session_id=? AND generation=? AND class=? AND outcome=? AND EXISTS (
SELECT 1 FROM go_stable_ask_admissions a
JOIN go_stable_ask_hosts h ON h.request_id=a.request_id
JOIN go_stable_ask_owners o ON o.request_id=a.request_id
JOIN go_stable_daemon_routes d ON d.task_id=a.task_id AND d.namespace=h.namespace AND d.runtime_instance=h.runtime_instance AND d.host_session_id=a.runtime_session_id AND d.generation=a.generation
JOIN stable_runtime_links l ON l.session_id=a.task_id AND l.namespace=h.namespace AND l.runtime_instance=h.runtime_instance AND l.runtime_session_id=a.runtime_session_id AND l.generation=a.generation AND l.status='live'
WHERE a.request_id=? AND a.task_id=? AND a.runtime_session_id=? AND a.generation=? AND a.grant_id=? AND a.class=? AND a.subject_json=? AND a.deadline_ms=? AND h.namespace=? AND h.runtime_instance=? AND o.epoch=? AND d.controller_epoch=? AND d.state IN ('active','dirty') AND d.write_fence_version=5 AND d.checkpoint_pending=0)`, string(outcome), request.RequestID, task, int64(session.Generation), request.Class, string(stableIngressPending), request.RequestID, task, session.SessionID, int64(session.Generation), request.GrantID, request.Class, string(request.Subject), strconv.FormatUint(request.DeadlineMS, 10), authority.Namespace, authority.Instance, epoch, epoch)
	if err != nil {
		return pending()
	}
	count, err := result.RowsAffected()
	if err != nil || count != 1 {
		return pending()
	}
	if clean {
		var after int64
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&after); err != nil {
			return pending()
		}
		if after-before != 2 {
			clean = false
			if _, err = conn.ExecContext(ctx, `UPDATE go_stable_daemon_routes SET state='dirty' WHERE task_id=? AND state='active'`, task); err != nil {
				return pending()
			}
		}
	}
	if clean {
		var beforeFinish int64
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&beforeFinish); err != nil {
			return pending()
		}
		if err = finishDaemonRouteWrite(ctx, conn, *row, request.DeferredOwnerEpoch, false); err != nil {
			return pending()
		}
		var afterFinish int64
		if err = conn.QueryRowContext(ctx, `SELECT total_changes()`).Scan(&afterFinish); err != nil || afterFinish-beforeFinish != 1 {
			return pending()
		}
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		return pending()
	}
	return outcome
}

// A recovered result is reported only when its answer and applied state still
// prove that exact outcome in the receipt transaction.
func validateRecoveredRenameOutcome(ctx context.Context, conn *sql.Conn, task string, authority runtimeipc.IngressAuthority, attempt json.RawMessage) (json.RawMessage, error) {
	var result struct {
		Outcome string `json:"outcome"`
		Result  struct {
			Type string `json:"type"`
		} `json:"result"`
	}
	if json.Unmarshal(attempt, &result) != nil {
		return nil, errors.New("invalid recovered rename outcome")
	}
	r := authority.Request
	var card, payload, option string
	var applied int64
	err := conn.QueryRowContext(ctx, `SELECT c.card_id,c.payload_json,i.option_id,i.applied FROM go_stable_ask_admissions a
JOIN go_stable_ask_hosts h ON h.request_id=a.request_id
JOIN go_stable_ask_owners o ON o.request_id=a.request_id
JOIN go_stable_rename_cards c ON c.request_id=a.request_id AND c.task_id=a.task_id AND c.runtime_instance=h.runtime_instance AND c.runtime_session_id=a.runtime_session_id AND c.generation=a.generation
JOIN go_stable_rename_intents i ON i.request_id=c.request_id AND i.task_id=c.task_id AND i.card_id=c.card_id
WHERE a.request_id=? AND a.task_id=? AND a.runtime_session_id=? AND a.generation=? AND a.grant_id=? AND a.class=? AND a.subject_json=? AND a.deadline_ms=? AND h.namespace=? AND h.runtime_instance=? AND o.epoch=? AND NOT EXISTS(SELECT 1 FROM go_stable_rename_route_claims q WHERE q.request_id=a.request_id)`, r.RequestID, task, r.Session.SessionID, int64(r.Session.Generation), r.GrantID, r.Class, string(r.Subject), strconv.FormatUint(r.DeadlineMS, 10), authority.Namespace, authority.Instance, strconv.FormatUint(authority.Epoch, 10)).Scan(&card, &payload, &option, &applied)
	if err != nil {
		return nil, err
	}
	var command struct{ Type, Title string }
	if json.Unmarshal(r.Subject, &command) != nil || command.Type != "agentRenameSelf" {
		return nil, errors.New("invalid recovered rename command")
	}
	if _, err = renamecard.Validate(json.RawMessage(payload), card, command.Title); err != nil {
		return nil, err
	}
	if result.Outcome == "completed" && result.Result.Type == "ack" && (option == "once" || option == "always") && applied == 1 {
		return attempt, nil
	}
	if result.Outcome == "failed" && option == "deny" && applied == 0 {
		return ingressOutcome("failed", fmt.Sprintf("the rename to %q was declined", command.Title)), nil
	}
	return nil, errors.New("recovered rename outcome requires reconciliation")
}
