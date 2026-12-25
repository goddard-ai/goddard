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
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

var errAgentPromptIngressUncertain = errors.New("agent prompt ingress requires reconciliation")

// commitStableAgentPromptQueue atomically persists an authorized queue entry,
// the exact host request and its successful receipt. The caller must re-inspect
// the request under the host controller gate, hold that gate through commit,
// hold the target queue gate, and revalidate settings and target resolution in
// authorize. A committed queue is not evidence that delivery was scheduled.
func (s *LiveSessions) commitStableAgentPromptQueue(ctx context.Context, source, target, namespace, instance string, epoch uint64, nowMS func() uint64, observed *runtimeipc.InspectedIngress, authorize func(context.Context, *sql.Conn) error) ([]json.RawMessage, error) {
	return s.commitCertifiedAgentPromptQueue(ctx, source, target, namespace, instance, epoch, nowMS, observed, authorize, nil)
}

func (s *LiveSessions) commitCertifiedAgentPromptQueue(ctx context.Context, source, target, namespace, instance string, epoch uint64, nowMS func() uint64, observed *runtimeipc.InspectedIngress, authorize func(context.Context, *sql.Conn) error, cert *agentPromptRouteCertification) ([]json.RawMessage, error) {
	invalid := errAgentPromptIngressUncertain
	if s == nil || observed == nil || authorize == nil || nowMS == nil || epoch == 0 || namespace == "" || !observed.Forwarded || observed.GrantAuthorized == nil || !*observed.GrantAuthorized || observed.GrantExpiresAtMS == nil || observed.Request.Session.Generation > math.MaxInt64 {
		return nil, invalid
	}
	initialMS := nowMS()
	if *observed.GrantExpiresAtMS <= initialMS || observed.Request.DeadlineMS <= initialMS || initialMS/1000 > math.MaxInt64 {
		return nil, invalid
	}
	var disposition struct {
		State string `json:"state"`
	}
	if json.Unmarshal(observed.Disposition, &disposition) != nil || disposition.State != "forwarded" {
		return nil, invalid
	}
	r := observed.Request
	if cert != nil && (cert.source.link.SessionID != source || cert.source.link.Namespace != namespace || cert.source.link.RuntimeInstance != instance || cert.source.link.RuntimeSessionID != r.Session.SessionID || cert.source.link.Generation != r.Session.Generation || cert.source.epoch != epoch) {
		return nil, invalid
	}
	for _, id := range []string{source, target, instance, r.RequestID, r.Session.SessionID, r.GrantID} {
		normal, err := wireuuid.Normalize(id)
		if err != nil || normal != id || id == "00000000-0000-0000-0000-000000000000" {
			return nil, invalid
		}
	}
	if r.Class != "cli" && r.Class != "mcp" && r.Class != "callback" {
		return nil, invalid
	}
	fields, err := strictFields(r.Subject, "type", "taskId", "threadId", "provider", "prompt", "delivery")
	if err != nil {
		return nil, invalid
	}
	var kind, selected, content string
	delivery, deliveryValid := agentPromptDelivery(fields)
	if json.Unmarshal(fields["type"], &kind) != nil || kind != "agentPrompt" || json.Unmarshal(fields["taskId"], &selected) != nil || selected != target || json.Unmarshal(fields["prompt"], &content) != nil || !deliveryValid {
		return nil, invalid
	}
	if delivery == "steer" || (delivery == "interrupt" && (cert == nil || !cert.interruptQueueAllowed)) {
		return nil, errAgentPromptSteerRequired
	}
	if raw := bytes.TrimSpace(fields["threadId"]); len(raw) != 0 && !bytes.Equal(raw, []byte("null")) {
		return nil, invalid
	}
	if raw := bytes.TrimSpace(fields["provider"]); len(raw) != 0 && !bytes.Equal(raw, []byte("null")) {
		var provider string
		if json.Unmarshal(raw, &provider) != nil {
			return nil, invalid
		}
		if _, ok := canonicalProvider(provider); !ok {
			return nil, invalid
		}
	}
	outcome := `{"outcome":"completed","result":{"type":"ack"}}`
	check := func(ctx context.Context, conn *sql.Conn) error {
		var current bool
		err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM stable_runtime_links l
JOIN go_stable_daemon_routes d ON d.task_id=l.session_id AND d.namespace=l.namespace AND d.runtime_instance=l.runtime_instance AND d.host_session_id=l.runtime_session_id AND d.generation=l.generation
JOIN sessions s ON s.id=l.session_id
WHERE l.session_id=? AND l.namespace=? AND l.runtime_instance=? AND l.runtime_session_id=? AND l.generation=? AND l.status='live' AND s.boss_managed=0 AND d.controller_epoch=? AND d.state IN ('active','dirty') AND d.write_fence_version=5 AND d.checkpoint_pending=0)`, source, namespace, instance, r.Session.SessionID, int64(r.Session.Generation), strconv.FormatUint(epoch, 10)).Scan(&current)
		if err != nil {
			return err
		}
		if !current {
			return invalid
		}
		if err = authorize(ctx, conn); err != nil {
			return err
		}
		commitMS := nowMS()
		if commitMS < initialMS || *observed.GrantExpiresAtMS <= commitMS || r.DeadlineMS <= commitMS || commitMS/1000 > math.MaxInt64 {
			return invalid
		}
		if _, err = conn.ExecContext(ctx, `CREATE TABLE IF NOT EXISTS go_stable_agent_prompt_admissions (request_id TEXT PRIMARY KEY, source_task TEXT NOT NULL, target_task TEXT NOT NULL, runtime_session_id TEXT NOT NULL, generation INTEGER NOT NULL, grant_id TEXT NOT NULL, class TEXT NOT NULL, subject_json TEXT NOT NULL, deadline_ms TEXT NOT NULL, namespace TEXT NOT NULL, runtime_instance TEXT NOT NULL, epoch TEXT NOT NULL)`); err != nil {
			return err
		}
		if _, err = conn.ExecContext(ctx, `INSERT INTO go_stable_agent_prompt_admissions(request_id,source_task,target_task,runtime_session_id,generation,grant_id,class,subject_json,deadline_ms,namespace,runtime_instance,epoch) VALUES (?,?,?,?,?,?,?,?,?,?,?,?)`, r.RequestID, source, target, r.Session.SessionID, int64(r.Session.Generation), r.GrantID, r.Class, string(r.Subject), strconv.FormatUint(r.DeadlineMS, 10), namespace, instance, strconv.FormatUint(epoch, 10)); err != nil {
			return err
		}
		_, err = conn.ExecContext(ctx, `INSERT INTO stable_runtime_receipts (request_id,session_id,generation,class,outcome,recorded_at) VALUES (?,?,?,?,?,?)`, r.RequestID, source, int64(r.Session.Generation), r.Class, outcome, int64(commitMS/1000))
		if err != nil {
			return err
		}
		finalMS := nowMS()
		if finalMS < commitMS || *observed.GrantExpiresAtMS <= finalMS || r.DeadlineMS <= finalMS {
			return invalid
		}
		return nil
	}
	return s.enqueueAgentPrompt(ctx, target, r.RequestID, source, content, initialMS/1000, check, cert)
}

// readStableAgentPromptReceipt must be called under a SQLite write reservation
// held through host reporting. Epoch is deliberately not compared: a successor
// on the same host may report a result committed by the previous owner.
func readStableAgentPromptReceipt(ctx context.Context, conn *sql.Conn, source string, session runtimeipc.SessionRef, request runtimeipc.ForwardedRequest, namespace, instance string) (json.RawMessage, bool, error) {
	uncertain := func() json.RawMessage {
		return ingressOutcome("uncertain", "agent prompt receipt identity requires reconciliation")
	}
	if conn == nil || session.Generation > math.MaxInt64 || request.Session != session {
		return uncertain(), true, nil
	}
	var receiptTask, receiptClass, receiptOutcome string
	var receiptGeneration int64
	err := conn.QueryRowContext(ctx, `SELECT session_id,generation,class,outcome FROM stable_runtime_receipts WHERE request_id=?`, request.RequestID).Scan(&receiptTask, &receiptGeneration, &receiptClass, &receiptOutcome)
	found := err == nil
	if err != nil && !errors.Is(err, sql.ErrNoRows) {
		return nil, false, err
	}
	if found && (receiptTask != source || receiptGeneration < 0 || uint64(receiptGeneration) != session.Generation || receiptClass != request.Class) {
		return ingressOutcome("failed", "agent prompt receipt belongs to another owner"), true, nil
	}
	outcome := json.RawMessage(receiptOutcome)
	if found && !validIngressOutcome(outcome) {
		return uncertain(), true, nil
	}
	var table bool
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_prompt_admissions')`).Scan(&table); err != nil {
		return nil, false, err
	}
	if !table {
		if found {
			return uncertain(), true, nil
		}
		return nil, false, nil
	}
	var task, target, sid, grant, class, subject, deadline, hostNamespace, hostInstance string
	var generation int64
	err = conn.QueryRowContext(ctx, `SELECT source_task,target_task,runtime_session_id,generation,grant_id,class,subject_json,deadline_ms,namespace,runtime_instance FROM go_stable_agent_prompt_admissions WHERE request_id=?`, request.RequestID).Scan(&task, &target, &sid, &generation, &grant, &class, &subject, &deadline, &hostNamespace, &hostInstance)
	if errors.Is(err, sql.ErrNoRows) {
		if found {
			return uncertain(), true, nil
		}
		return nil, false, nil
	}
	if err != nil {
		return nil, false, err
	}
	if !found || namespace == "" || instance == "" || subject == "null" {
		return uncertain(), true, nil
	}
	if task != source || sid != session.SessionID || generation < 0 || uint64(generation) != session.Generation || grant != request.GrantID || class != request.Class || subject != string(request.Subject) || deadline != strconv.FormatUint(request.DeadlineMS, 10) || hostNamespace != namespace || hostInstance != instance {
		return ingressOutcome("failed", "agent prompt request does not match its admission"), true, nil
	}
	var command struct {
		Type   string `json:"type"`
		TaskID string `json:"taskId"`
	}
	if json.Unmarshal(request.Subject, &command) != nil || command.Type != "agentPrompt" || command.TaskID != target {
		return uncertain(), true, nil
	}
	return outcome, true, nil
}

// reportStableAgentPromptReceipt holds the write reservation through the
// report, so deletion cannot redact either task between validation and use.
// The caller holds the controller gate and freshly inspects the host request.
func reportStableAgentPromptReceipt(ctx context.Context, db *sql.DB, source string, session runtimeipc.SessionRef, request runtimeipc.ForwardedRequest, namespace, instance string, report func(json.RawMessage) (bool, error)) (bool, error) {
	if db == nil || report == nil {
		return false, errors.New("agent prompt receipt reporting is unavailable")
	}
	conn, err := db.Conn(ctx)
	if err != nil {
		return false, err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return false, err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	marked, err := bossPromptReceiptMarked(ctx, conn, request.RequestID)
	if err != nil {
		return false, err
	}
	if marked {
		return false, errAgentPromptBossRecovery
	}
	outcome, found, err := readStableAgentPromptReceipt(ctx, conn, source, session, request, namespace, instance)
	if err != nil || !found {
		return false, err
	}
	var value struct {
		Outcome string `json:"outcome"`
		Result  struct {
			Type string `json:"type"`
		} `json:"result"`
	}
	if json.Unmarshal(outcome, &value) != nil || value.Outcome != "completed" || value.Result.Type != "ack" {
		return false, nil
	}
	return report(outcome)
}
