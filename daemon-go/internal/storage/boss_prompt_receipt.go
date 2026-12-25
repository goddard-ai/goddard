package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"math"
	"strconv"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// Boss ticket admissions carry a kind in the shared binding row. Legacy
// admissions without the column are ordinary task admissions.
func bossPromptReceiptMarked(ctx context.Context, conn *sql.Conn, request string) (bool, error) {
	var column bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM pragma_table_info('go_stable_agent_prompt_admissions') WHERE name='admission_kind')`).Scan(&column); err != nil || !column {
		return false, err
	}
	var kind string
	err := conn.QueryRowContext(ctx, `SELECT admission_kind FROM go_stable_agent_prompt_admissions WHERE request_id=?`, request).Scan(&kind)
	if errors.Is(err, sql.ErrNoRows) {
		return false, nil
	}
	return kind != "ordinary", err
}

// ExperimentalBossPromptReceipt binds a queued-ticket mutation to the exact
// inspected host request and its durable result. The caller must hold the
// controller and Boss authority gates, an immediate FULL-synchronous SQLite
// transaction, and the source lifecycle gate through commit. validateSource
// must only read transaction-local state and verify that the source route and
// owner still match the host; mutate must make no writes when it returns false.
// The caller must certify all route and trigger effects before commit.
// On any error the caller must roll back. The receipt must commit before any
// host report; reporting also needs fresh source and receipt certification.
// This does not schedule a ticket or report the result to the host and is not
// production ingress integration.
// Existing receipts are returned without calling mutate again.
func ExperimentalBossPromptReceipt(ctx context.Context, conn *sql.Conn, source, target, namespace, instance string, epoch uint64, expected runtimeipc.ForwardedRequest, observed *runtimeipc.InspectedIngress, nowMS func() uint64, validateSource func(context.Context, *sql.Conn) error, mutate func(context.Context, *sql.Conn, string) (bool, error)) (json.RawMessage, bool, error) {
	invalid := errAgentPromptIngressUncertain
	if ctx == nil || conn == nil || observed == nil || nowMS == nil || validateSource == nil || mutate == nil || epoch == 0 || namespace == "" || expected.Session.Generation > math.MaxInt64 {
		return nil, false, invalid
	}
	for _, id := range []string{source, target, instance, expected.RequestID, expected.Session.SessionID, expected.GrantID} {
		normal, err := wireuuid.Normalize(id)
		if err != nil || normal != id || id == "00000000-0000-0000-0000-000000000000" {
			return nil, false, invalid
		}
	}
	if expected.Class != "cli" && expected.Class != "mcp" && expected.Class != "callback" {
		return nil, false, invalid
	}
	if observed.Request.RequestID != expected.RequestID || observed.Request.Session != expected.Session || observed.Request.GrantID != expected.GrantID || observed.Request.Class != expected.Class || observed.Request.DeadlineMS != expected.DeadlineMS || !bytes.Equal(observed.Request.Subject, expected.Subject) || !observed.Forwarded {
		return nil, false, invalid
	}
	var disposition struct {
		State string `json:"state"`
	}
	if json.Unmarshal(observed.Disposition, &disposition) != nil || disposition.State != "forwarded" {
		return nil, false, invalid
	}
	fields, err := strictFields(expected.Subject, "type", "taskId", "threadId", "provider", "prompt", "delivery")
	if err != nil {
		return nil, false, invalid
	}
	var kind, selected, prompt string
	_, deliveryValid := agentPromptDelivery(fields)
	if json.Unmarshal(fields["type"], &kind) != nil || kind != "agentPrompt" || json.Unmarshal(fields["taskId"], &selected) != nil || selected != target || json.Unmarshal(fields["prompt"], &prompt) != nil || strings.TrimSpace(prompt) == "" || !deliveryValid {
		return nil, false, invalid
	}
	if raw := bytes.TrimSpace(fields["threadId"]); len(raw) != 0 && !bytes.Equal(raw, []byte("null")) {
		return nil, false, invalid
	}
	if raw := bytes.TrimSpace(fields["provider"]); len(raw) != 0 && !bytes.Equal(raw, []byte("null")) {
		var provider string
		if json.Unmarshal(raw, &provider) != nil {
			return nil, false, invalid
		}
		if _, ok := canonicalProvider(provider); !ok {
			return nil, false, invalid
		}
	}
	if err := conn.Raw(func(driverConn any) error {
		sqlite, ok := driverConn.(interface{ AutoCommit() bool })
		if !ok || sqlite.AutoCommit() {
			return errors.New("Boss prompt receipt requires a SQLite transaction")
		}
		return nil
	}); err != nil {
		return nil, false, err
	}
	var synchronous int
	if err := conn.QueryRowContext(ctx, `PRAGMA synchronous`).Scan(&synchronous); err != nil {
		return nil, false, err
	}
	if synchronous < 2 {
		return nil, false, errors.New("Boss prompt receipt requires FULL synchronous durability")
	}
	var beforeSource, afterSource, sourceSchema, checkedSchema int64
	if err := conn.QueryRowContext(ctx, `SELECT total_changes(),(SELECT schema_version FROM pragma_schema_version)`).Scan(&beforeSource, &sourceSchema); err != nil {
		return nil, false, err
	}
	if err := validateSource(ctx, conn); err != nil {
		return nil, false, err
	}
	if err := conn.QueryRowContext(ctx, `SELECT total_changes(),(SELECT schema_version FROM pragma_schema_version)`).Scan(&afterSource, &checkedSchema); err != nil || beforeSource != afterSource || sourceSchema != checkedSchema {
		return nil, false, invalid
	}
	marked, err := bossPromptReceiptMarked(ctx, conn, expected.RequestID)
	if err != nil {
		return nil, false, err
	}
	outcome, found, err := readStableAgentPromptReceipt(ctx, conn, source, expected.Session, expected, namespace, instance)
	if err != nil {
		return nil, false, err
	}
	if marked != found {
		return nil, false, invalid
	}
	if found {
		var admissionKind string
		if err := conn.QueryRowContext(ctx, `SELECT admission_kind FROM go_stable_agent_prompt_admissions WHERE request_id=?`, expected.RequestID).Scan(&admissionKind); err != nil || admissionKind != "boss-ticket-v1" {
			return nil, false, invalid
		}
		if !bytes.Equal(outcome, []byte(`{"outcome":"completed","result":{"type":"ack"}}`)) {
			return nil, false, invalid
		}
		return outcome, true, nil
	}
	initial := nowMS()
	if observed.GrantAuthorized == nil || !*observed.GrantAuthorized || observed.GrantExpiresAtMS == nil || initial >= *observed.GrantExpiresAtMS || initial >= expected.DeadlineMS || initial/1000 > math.MaxInt64 {
		return nil, false, invalid
	}
	var beforeMutation, afterMutation, mutationSchema, afterMutationSchema int64
	if err := conn.QueryRowContext(ctx, `SELECT total_changes(),(SELECT schema_version FROM pragma_schema_version)`).Scan(&beforeMutation, &mutationSchema); err != nil {
		return nil, false, err
	}
	accounting := &bossWriteAccounting{}
	mutationContext := context.WithValue(ctx, bossWriteAccountingKey{}, accounting)
	appended, err := mutate(mutationContext, conn, prompt)
	if err != nil {
		return nil, false, err
	}
	if err := conn.QueryRowContext(ctx, `SELECT total_changes(),(SELECT schema_version FROM pragma_schema_version)`).Scan(&afterMutation, &afterMutationSchema); err != nil || afterMutation-beforeMutation != accounting.effects || mutationSchema != afterMutationSchema || (appended && accounting.writes == 0) || (!appended && accounting.writes != 0) {
		return nil, false, invalid
	}
	if !appended {
		return nil, false, nil
	}
	committedAt := nowMS()
	if committedAt < initial || committedAt >= *observed.GrantExpiresAtMS || committedAt >= expected.DeadlineMS || committedAt/1000 > math.MaxInt64 {
		return nil, false, invalid
	}
	if _, err := conn.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_agent_prompt_admissions (request_id TEXT PRIMARY KEY, source_task TEXT NOT NULL, target_task TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, grant_id TEXT NOT NULL, class TEXT NOT NULL, subject_json TEXT NOT NULL, deadline_ms TEXT NOT NULL, namespace TEXT NOT NULL, runtime_instance TEXT NOT NULL, epoch TEXT NOT NULL)`); err != nil {
		return nil, false, err
	}
	var hasKind bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM pragma_table_info('go_stable_agent_prompt_admissions') WHERE name='admission_kind')`).Scan(&hasKind); err != nil {
		return nil, false, err
	}
	if !hasKind {
		if _, err := conn.ExecContext(ctx, `ALTER TABLE go_stable_agent_prompt_admissions ADD COLUMN admission_kind TEXT NOT NULL DEFAULT 'ordinary'`); err != nil {
			return nil, false, err
		}
	}
	var beforeReceipt, afterReceipt, receiptSchema, afterReceiptSchema int64
	if err := conn.QueryRowContext(ctx, `SELECT total_changes(),(SELECT schema_version FROM pragma_schema_version)`).Scan(&beforeReceipt, &receiptSchema); err != nil {
		return nil, false, err
	}
	admission, err := conn.ExecContext(ctx, `INSERT INTO go_stable_agent_prompt_admissions(request_id,source_task,target_task,runtime_session_id,generation,grant_id,class,subject_json,deadline_ms,namespace,runtime_instance,epoch,admission_kind) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)`, expected.RequestID, source, target, expected.Session.SessionID, int64(expected.Session.Generation), expected.GrantID, expected.Class, string(expected.Subject), strconv.FormatUint(expected.DeadlineMS, 10), namespace, instance, strconv.FormatUint(epoch, 10), "boss-ticket-v1")
	if err != nil {
		return nil, false, err
	}
	if affected, err := admission.RowsAffected(); err != nil || affected != 1 {
		return nil, false, invalid
	}
	outcome = json.RawMessage(`{"outcome":"completed","result":{"type":"ack"}}`)
	receipt, err := conn.ExecContext(ctx, `INSERT INTO stable_runtime_receipts (request_id,session_id,generation,class,outcome,recorded_at) VALUES (?,?,?,?,?,?)`, expected.RequestID, source, int64(expected.Session.Generation), expected.Class, string(outcome), int64(committedAt/1000))
	if err != nil {
		return nil, false, err
	}
	if affected, err := receipt.RowsAffected(); err != nil || affected != 1 {
		return nil, false, invalid
	}
	if err := conn.QueryRowContext(ctx, `SELECT total_changes(),(SELECT schema_version FROM pragma_schema_version)`).Scan(&afterReceipt, &afterReceiptSchema); err != nil || afterReceipt-beforeReceipt != 2 || receiptSchema != afterReceiptSchema {
		return nil, false, invalid
	}
	final := nowMS()
	if final < committedAt || final >= *observed.GrantExpiresAtMS || final >= expected.DeadlineMS {
		return nil, false, invalid
	}
	return outcome, true, nil
}
