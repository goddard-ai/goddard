package storage

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"encoding/json"
	"errors"
	"math"
	"strconv"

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

// Computer commands can contain supplied form values or private scripts.
// They cannot be recovered by execution, so only retain an identity for
// checking redelivery. A JSON string cannot be confused with a command object.
func ingressAdmissionSubject(request runtimeipc.ForwardedRequest) string {
	if !isDeferredComputerUse(request) {
		return string(request.Subject)
	}
	sum := sha256.Sum256(request.Subject)
	return `"computer-use-sha256:` + hex.EncodeToString(sum[:]) + `"`
}

func matchesAdmissionSubject(stored string, request runtimeipc.ForwardedRequest) bool {
	if len(stored) > 0 && stored[0] == '"' {
		return isDeferredComputerUse(request) && stored == ingressAdmissionSubject(request)
	}
	// Older admissions retained the original command object.
	return stored == string(request.Subject)
}

// readStableIngressReceipt never executes work. It is safe to replay its
// returned snapshot even if the row is later removed or changed.
func readStableIngressReceipt(ctx context.Context, db *sql.DB, taskID string, session runtimeipc.SessionRef, request runtimeipc.ForwardedRequest, now uint64, host ...string) (json.RawMessage, bool, error) {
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
	if class != request.Class {
		return ingressOutcome("failed", "ingress receipt belongs to another class"), true, nil
	}
	var hasAdmissions, boundAdmission bool
	if err := db.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_ask_admissions')`).Scan(&hasAdmissions); err != nil {
		return nil, false, err
	}
	if hasAdmissions {
		var storedTask, storedSession, storedGrant, storedClass, storedSubject, storedDeadline string
		var storedGeneration int64
		err := db.QueryRowContext(ctx, `SELECT task_id,runtime_session_id,generation,grant_id,class,subject_json,deadline_ms FROM go_stable_ask_admissions WHERE request_id=?`, requestID).Scan(&storedTask, &storedSession, &storedGeneration, &storedGrant, &storedClass, &storedSubject, &storedDeadline)
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return nil, false, err
		}
		if err == nil && (storedTask != task || storedSession != sid || storedGeneration < 0 || uint64(storedGeneration) != session.Generation || storedGrant != request.GrantID || storedClass != request.Class || !matchesAdmissionSubject(storedSubject, request) || storedDeadline != strconv.FormatUint(request.DeadlineMS, 10)) {
			return ingressOutcome("failed", "ingress request does not match its admission"), true, nil
		}
		boundAdmission = err == nil
	}
	if (isDeferredAgentRename(request) || isDeferredAgentCreate(request) || isDeferredComputerUse(request)) && !boundAdmission {
		return ingressOutcome("uncertain", "deferred admission identity is unavailable"), true, nil
	}
	var hasHosts, boundHost bool
	if err := db.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_ask_hosts')`).Scan(&hasHosts); err != nil {
		return nil, false, err
	}
	if hasHosts {
		var namespace, instance string
		err := db.QueryRowContext(ctx, `SELECT namespace,runtime_instance FROM go_stable_ask_hosts WHERE request_id=?`, requestID).Scan(&namespace, &instance)
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return nil, false, err
		}
		if err == nil {
			boundHost = true
			if len(host) != 2 && len(host) != 3 {
				return ingressOutcome("uncertain", "ingress host identity is unavailable"), true, nil
			}
			if namespace != host[0] || instance != host[1] {
				return ingressOutcome("failed", "ingress receipt belongs to another runtime host"), true, nil
			}
		}
	}
	if (isDeferredAgentRename(request) || isDeferredAgentCreate(request) || isDeferredComputerUse(request)) && len(host) != 0 && !boundHost {
		return ingressOutcome("uncertain", "deferred ingress host identity is unavailable"), true, nil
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
	claimed, outcome := reserveStableIngress(ctx, db, taskID, session, request, now, execute)
	if !claimed {
		return outcome
	}
	return completeStableIngress(ctx, db, taskID, session, request, execute)
}

// reserveStableIngress persists acceptance before any effect. A pre-existing
// pending receipt remains uncertain after a crash and is never re-executed.
func reserveStableIngress(ctx context.Context, db *sql.DB, taskID string, session runtimeipc.SessionRef, request runtimeipc.ForwardedRequest, now uint64, execute func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage, host ...string) (bool, json.RawMessage) {
	if isDeferredAgentRename(request) && len(host) == 3 {
		return reserveStableRenameIngress(ctx, db, taskID, session, request, now, execute, host[0], host[1], host[2])
	}
	failed := func(detail string) json.RawMessage { return ingressOutcome("failed", detail) }
	uncertain := func(detail string) json.RawMessage { return ingressOutcome("uncertain", detail) }
	task, taskErr := wireuuid.Normalize(taskID)
	sid, sessionErr := wireuuid.Normalize(session.SessionID)
	requestSession, requestSessionErr := wireuuid.Normalize(request.Session.SessionID)
	requestID, requestErr := wireuuid.Normalize(request.RequestID)
	if db == nil || execute == nil || taskErr != nil || sessionErr != nil || requestSessionErr != nil || requestErr != nil || requestSession != sid || request.Session.Generation != session.Generation || session.Generation > math.MaxInt64 || now > math.MaxInt64 || (request.Class != "cli" && request.Class != "mcp" && request.Class != "callback") {
		return false, failed("ingress session binding mismatch")
	}
	read := func() (json.RawMessage, bool, error) {
		return readStableIngressReceipt(ctx, db, task, session, request, now, host...)
	}
	if outcome, found, err := read(); err != nil {
		return false, uncertain("the receipts store could not be read")
	} else if found {
		return false, outcome
	}
	tx, err := db.BeginTx(ctx, nil)
	if err != nil {
		return false, uncertain("execution acceptance could not be persisted")
	}
	defer tx.Rollback()
	result, err := tx.ExecContext(ctx, `INSERT INTO stable_runtime_receipts (request_id, session_id, generation, class, outcome, recorded_at) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT(request_id) DO NOTHING`, requestID, task, int64(session.Generation), request.Class, string(stableIngressPending), int64(now))
	if err != nil {
		return false, uncertain("execution acceptance could not be persisted")
	}
	inserted, err := result.RowsAffected()
	if err != nil {
		return false, uncertain("execution acceptance could not be persisted")
	}
	if inserted != 1 {
		_ = tx.Rollback()
		outcome, found, err := read()
		if err != nil || !found {
			return false, uncertain("the receipts store could not be read")
		}
		return false, outcome
	}
	if isDeferredAgentAsk(request) || isDeferredAgentRename(request) || isDeferredAgentArchive(request) || isDeferredAgentCreate(request) || isDeferredComputerUse(request) {
		// These legacy-named tables bind the identity of deferred
		// commands. Admission alone proves neither publication nor an answer.
		_, err = tx.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_ask_admissions (request_id TEXT PRIMARY KEY, task_id TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, grant_id TEXT NOT NULL, class TEXT NOT NULL, subject_json TEXT NOT NULL, deadline_ms TEXT NOT NULL)`)
		if err == nil {
			_, err = tx.ExecContext(ctx, `INSERT INTO go_stable_ask_admissions VALUES (?, ?, ?, ?, ?, ?, ?, ?)`, requestID, task, sid, int64(session.Generation), request.GrantID, request.Class, ingressAdmissionSubject(request), strconv.FormatUint(request.DeadlineMS, 10))
		}
		if err == nil && len(host) != 0 {
			instance, identityErr := "", error(nil)
			if (len(host) == 2 || len(host) == 3) && host[0] != "" {
				instance, identityErr = wireuuid.Normalize(host[1])
			} else {
				identityErr = errors.New("invalid host identity")
			}
			if identityErr != nil || instance != host[1] {
				err = errors.New("invalid host identity")
			} else {
				_, err = tx.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_ask_hosts (request_id TEXT PRIMARY KEY, namespace TEXT NOT NULL, runtime_instance TEXT NOT NULL)`)
				if err == nil {
					_, err = tx.ExecContext(ctx, `INSERT INTO go_stable_ask_hosts VALUES (?, ?, ?)`, requestID, host[0], instance)
				}
				if err == nil && len(host) == 3 {
					epoch, parseErr := strconv.ParseUint(host[2], 10, 64)
					if parseErr != nil || epoch == 0 || strconv.FormatUint(epoch, 10) != host[2] {
						err = errors.New("invalid ingress owner epoch")
					} else {
						_, err = tx.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_ask_owners (request_id TEXT PRIMARY KEY, epoch TEXT NOT NULL)`)
						if err == nil {
							_, err = tx.ExecContext(ctx, `INSERT INTO go_stable_ask_owners VALUES (?, ?)`, requestID, host[2])
						}
					}
				}
			}
		}
		if err != nil {
			return false, uncertain("execution acceptance could not be persisted")
		}
	}
	if err = tx.Commit(); err != nil {
		return false, uncertain("execution acceptance could not be persisted")
	}
	return true, nil
}

// completeStableIngress only runs after successful reservation. Failed writes
// retain the original uncertain receipt, so a reconnect cannot repeat work.
func completeStableIngress(ctx context.Context, db *sql.DB, taskID string, session runtimeipc.SessionRef, request runtimeipc.ForwardedRequest, execute func(context.Context, runtimeipc.ForwardedRequest) json.RawMessage) json.RawMessage {
	task, _ := wireuuid.Normalize(taskID)
	requestID, _ := wireuuid.Normalize(request.RequestID)
	outcome := execute(ctx, request)
	if !validIngressOutcome(outcome) {
		return append(json.RawMessage(nil), stableIngressPending...)
	}
	if request.DeferredExecution && isDeferredAgentRename(request) {
		return completeStableRenameIngress(ctx, db, task, session, request, outcome)
	}
	var answer struct {
		Outcome string `json:"outcome"`
		Result  struct {
			Type string `json:"type"`
		} `json:"result"`
	}
	if request.DeferredExecution && isDeferredAgentAsk(request) && json.Unmarshal(outcome, &answer) == nil && answer.Outcome == "completed" && answer.Result.Type == "agentAskResult" {
		if err := completeStableAgentAsk(ctx, db, task, session, requestID, request.Class, outcome, request.DeferredOwnerEpoch); err != nil {
			return append(json.RawMessage(nil), stableIngressPending...)
		}
		return outcome
	}
	query := `UPDATE stable_runtime_receipts SET outcome = ? WHERE request_id = ? AND session_id = ? AND generation = ? AND class = ? AND outcome = ?`
	args := []any{string(outcome), requestID, task, int64(session.Generation), request.Class, string(stableIngressPending)}
	if request.DeferredExecution && (isDeferredAgentAsk(request) || isDeferredAgentArchive(request) || isDeferredAgentCreate(request) || isDeferredComputerUse(request)) {
		if request.DeferredOwnerEpoch == 0 {
			return append(json.RawMessage(nil), stableIngressPending...)
		}
		query += ` AND EXISTS (SELECT 1 FROM go_stable_ask_owners WHERE request_id = ? AND epoch = ?)`
		args = append(args, requestID, strconv.FormatUint(request.DeferredOwnerEpoch, 10))
	}
	updated, err := db.ExecContext(ctx, query, args...)
	if err != nil {
		return append(json.RawMessage(nil), stableIngressPending...)
	}
	count, err := updated.RowsAffected()
	if err != nil || count != 1 {
		return append(json.RawMessage(nil), stableIngressPending...)
	}
	return outcome
}
