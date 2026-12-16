package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

var stableIngressPending = json.RawMessage(`{"detail":"daemon execution accepted; outcome requires reconciliation","outcome":"uncertain"}`)

func ingressOutcome(kind, detail string) json.RawMessage {
	raw, _ := json.Marshal(map[string]string{"outcome": kind, "detail": detail})
	return raw
}

func validIngressOutcome(raw json.RawMessage) bool {
	var value struct {
		Outcome string          `json:"outcome"`
		Result  json.RawMessage `json:"result"`
		Detail  *string         `json:"detail"`
	}
	if json.Unmarshal(raw, &value) != nil {
		return false
	}
	return (value.Outcome == "completed" && len(value.Result) != 0) || ((value.Outcome == "failed" || value.Outcome == "uncertain") && value.Detail != nil)
}

// readStableIngressReceipt never executes work. It is safe to replay its
// returned snapshot even if the row is later removed or changed.
func readStableIngressReceipt(ctx context.Context, db *sql.DB, taskID string, session runtimeipc.SessionRef, request runtimeipc.ForwardedRequest, now uint64) (json.RawMessage, bool, error) {
	task, taskErr := wireuuid.Normalize(taskID)
	sid, sessionErr := wireuuid.Normalize(session.SessionID)
	requestSession, requestSessionErr := wireuuid.Normalize(request.Session.SessionID)
	requestID, requestErr := wireuuid.Normalize(request.RequestID)
	if db == nil || taskErr != nil || sessionErr != nil || requestSessionErr != nil || requestErr != nil || requestSession != sid || request.Session.Generation != session.Generation || session.Generation > math.MaxInt64 || now > math.MaxInt64 || (request.Class != "cli" && request.Class != "mcp" && request.Class != "callback") {
		return ingressOutcome("failed", "ingress session binding mismatch"), true, nil
	}
	var owner, class, outcome string
	var generation int64
	err := db.QueryRowContext(ctx, `SELECT session_id, generation, class, outcome FROM stable_runtime_receipts WHERE request_id = ?`, requestID).Scan(&owner, &generation, &class, &outcome)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, false, nil
	}
	if err != nil {
		return nil, false, err
	}
	if owner != task || generation < 0 || uint64(generation) != session.Generation {
		return ingressOutcome("failed", "ingress receipt belongs to another owner"), true, nil
	}
	if !validIngressOutcome(json.RawMessage(outcome)) {
		return ingressOutcome("uncertain", "a recorded receipt could not be decoded"), true, nil
	}
	return json.RawMessage(outcome), true, nil
}

// ServeStableIngress records acceptance before executing a forwarded request.
// A lost result leaves an uncertain receipt that subsequent calls replay. The
// caller must hold the runtime's service gate, verify its current epoch and
// route the request to the matching live attachment before calling this.
// execute must return a runtime ForwardedOutcome and must not be retried after
// a panic, cancellation, or an unconfirmed effect.
func ServeStableIngress(ctx context.Context, db *sql.DB, taskID string, session runtimeipc.SessionRef, request runtimeipc.ForwardedRequest, now uint64, execute func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage) json.RawMessage {
	failed := func(detail string) json.RawMessage { return ingressOutcome("failed", detail) }
	uncertain := func(detail string) json.RawMessage { return ingressOutcome("uncertain", detail) }
	task, taskErr := wireuuid.Normalize(taskID)
	sid, sessionErr := wireuuid.Normalize(session.SessionID)
	requestSession, requestSessionErr := wireuuid.Normalize(request.Session.SessionID)
	requestID, requestErr := wireuuid.Normalize(request.RequestID)
	if db == nil || execute == nil || taskErr != nil || sessionErr != nil || requestSessionErr != nil || requestErr != nil || requestSession != sid || request.Session.Generation != session.Generation || session.Generation > math.MaxInt64 || now > math.MaxInt64 || (request.Class != "cli" && request.Class != "mcp" && request.Class != "callback") {
		return failed("ingress session binding mismatch")
	}
	read := func() (json.RawMessage, bool, error) {
		return readStableIngressReceipt(ctx, db, task, session, request, now)
	}
	if outcome, found, err := read(); err != nil {
		return uncertain("the receipts store could not be read")
	} else if found {
		return outcome
	}
	result, err := db.ExecContext(ctx, `INSERT INTO stable_runtime_receipts (request_id, session_id, generation, class, outcome, recorded_at) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT(request_id) DO NOTHING`, requestID, task, int64(session.Generation), request.Class, string(stableIngressPending), int64(now))
	if err != nil {
		return uncertain("execution acceptance could not be persisted")
	}
	inserted, err := result.RowsAffected()
	if err != nil {
		return uncertain("execution acceptance could not be persisted")
	}
	if inserted != 1 {
		outcome, found, err := read()
		if err != nil || !found {
			return uncertain("the receipts store could not be read")
		}
		return outcome
	}
	outcome := execute(ctx, request)
	if !validIngressOutcome(outcome) {
		return append(json.RawMessage(nil), stableIngressPending...)
	}
	updated, err := db.ExecContext(ctx, `UPDATE stable_runtime_receipts SET outcome = ? WHERE request_id = ? AND session_id = ? AND generation = ? AND class = ? AND outcome = ?`, string(outcome), requestID, task, int64(session.Generation), request.Class, string(stableIngressPending))
	if err != nil {
		return append(json.RawMessage(nil), stableIngressPending...)
	}
	count, err := updated.RowsAffected()
	if err != nil || count != 1 {
		return append(json.RawMessage(nil), stableIngressPending...)
	}
	return outcome
}
