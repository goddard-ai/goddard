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

// This experimental journal is distinct from new-turn submissions: replaying
// a steer as Submit would open a second turn. It is not wired to ingress yet.
const agentSteerIntentSchema = `CREATE TABLE IF NOT EXISTS go_stable_agent_steer_intents (
 request_id TEXT PRIMARY KEY, command_id TEXT NOT NULL UNIQUE, delivery_id TEXT NOT NULL UNIQUE,
 source_task TEXT NOT NULL, target_task TEXT NOT NULL, namespace TEXT NOT NULL, runtime_instance TEXT NOT NULL,
 source_session TEXT NOT NULL, source_generation INTEGER NOT NULL, grant_id TEXT NOT NULL, class TEXT NOT NULL,
 subject_json TEXT NOT NULL, deadline_ms TEXT NOT NULL, target_session TEXT NOT NULL, target_generation INTEGER NOT NULL,
 turn_id TEXT NOT NULL, product_turn_id TEXT, action_json TEXT NOT NULL, epoch TEXT NOT NULL,
 phase TEXT NOT NULL CHECK(phase IN ('prepared','attempting','recorded','redacted')), receipt_json TEXT
)`

type agentSteerIntent struct {
	Request                                     runtimeipc.ForwardedRequest
	Source, Target, Namespace, Instance         string
	TargetSession                               runtimeipc.SessionRef
	Command, Delivery, Turn, ProductTurn, Input string
	Epoch                                       uint64
}

func agentSteerCommandExists(ctx context.Context, conn *sql.Conn, first, second string) (bool, error) {
	var exists bool
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_agent_steer_intents')`).Scan(&exists); err != nil || !exists {
		return false, err
	}
	var collision bool
	err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_agent_steer_intents WHERE command_id IN (?,?))`, first, second).Scan(&collision)
	return collision, err
}

func ensureAgentSteerIntentSchema(ctx context.Context, conn *sql.Conn) error {
	if _, err := conn.ExecContext(ctx, agentSteerIntentSchema); err != nil {
		return err
	}
	rows, err := conn.QueryContext(ctx, `PRAGMA table_info(go_stable_agent_steer_intents)`)
	if err != nil {
		return err
	}
	found := false
	for rows.Next() {
		var cid, notnull, pk int
		var name, kind string
		var defaultValue sql.NullString
		if err = rows.Scan(&cid, &name, &kind, &notnull, &defaultValue, &pk); err != nil {
			rows.Close()
			return err
		}
		found = found || name == "product_turn_id"
	}
	err = rows.Err()
	_ = rows.Close()
	if err != nil || found {
		return err
	}
	_, err = conn.ExecContext(ctx, `ALTER TABLE go_stable_agent_steer_intents ADD COLUMN product_turn_id TEXT`)
	return err
}

// insertAgentSteerIntent runs inside the caller's write transaction, after it
// has freshly verified the host request, settings, both task owners and their
// route fences. The caller keeps those fences through commit. This records the
// exact provider input before any host contact; it does not authorize dispatch.
func insertAgentSteerIntent(ctx context.Context, conn *sql.Conn, intent agentSteerIntent) error {
	if conn == nil || intent.Namespace == "" || intent.Epoch == 0 || intent.Request.Session.Generation > math.MaxInt64 || intent.TargetSession.Generation > math.MaxInt64 || intent.Request.DeadlineMS == 0 || !oneOf(intent.Request.Class, "cli", "mcp", "callback") {
		return errors.New("invalid agent steer intent")
	}
	for _, value := range []string{intent.Request.RequestID, intent.Request.Session.SessionID, intent.Request.GrantID, intent.Source, intent.Target, intent.Instance, intent.TargetSession.SessionID, intent.Command, intent.Delivery, intent.Turn} {
		id, err := wireuuid.Normalize(value)
		if err != nil || id != value || id == "00000000-0000-0000-0000-000000000000" {
			return errors.New("invalid agent steer identity")
		}
	}
	fields, err := strictFields(intent.Request.Subject, "type", "taskId", "threadId", "provider", "prompt", "delivery")
	if err != nil || jsonString(fields["type"]) != "agentPrompt" || jsonString(fields["taskId"]) != intent.Target || strings.TrimSpace(jsonString(fields["prompt"])) == "" {
		return errors.New("invalid agent steer request")
	}
	if raw, exists := fields["delivery"]; exists {
		var supplied *string
		if json.Unmarshal(raw, &supplied) != nil || supplied == nil || !oneOf(*supplied, "interrupt", "steer") {
			return errors.New("invalid agent steer delivery")
		}
	}
	if raw := bytes.TrimSpace(fields["threadId"]); len(raw) > 0 && !bytes.Equal(raw, []byte("null")) {
		return errors.New("agent steer target requires reconciliation")
	}
	if raw := bytes.TrimSpace(fields["provider"]); len(raw) > 0 && !bytes.Equal(raw, []byte("null")) {
		var provider string
		if json.Unmarshal(raw, &provider) != nil {
			return errors.New("invalid agent steer provider")
		}
		if _, ok := canonicalProvider(provider); !ok {
			return errors.New("invalid agent steer provider")
		}
	}
	if strings.TrimSpace(intent.Input) == "" {
		return errors.New("invalid agent steer input")
	}
	action, err := runtimeipc.SteerAction(intent.Delivery, intent.Turn, intent.Input)
	if err != nil {
		return err
	}
	if err = ensureAgentSteerIntentSchema(ctx, conn); err != nil {
		return err
	}
	for _, lookup := range []func(context.Context, *sql.Conn, string, string) (bool, error){deferredCancelCommandExists, switchStopCommandExists, configCommandExists} {
		collision, err := lookup(ctx, conn, intent.Command, intent.Command)
		if err != nil {
			return err
		}
		if collision {
			return errors.New("runtime command identity was already used")
		}
	}
	var submissions bool
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_submission_intents')`).Scan(&submissions); err != nil {
		return err
	}
	if submissions {
		var collision bool
		if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_submission_intents WHERE submit_command_id=? OR permit_command_id=?)`, intent.Command, intent.Command).Scan(&collision); err != nil {
			return err
		}
		if collision {
			return errors.New("runtime command identity was already used")
		}
	}
	_, err = conn.ExecContext(ctx, `INSERT INTO go_stable_agent_steer_intents(request_id,command_id,delivery_id,source_task,target_task,namespace,runtime_instance,source_session,source_generation,grant_id,class,subject_json,deadline_ms,target_session,target_generation,turn_id,action_json,epoch,phase) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,'prepared')`, intent.Request.RequestID, intent.Command, intent.Delivery, intent.Source, intent.Target, intent.Namespace, intent.Instance, intent.Request.Session.SessionID, int64(intent.Request.Session.Generation), intent.Request.GrantID, intent.Request.Class, string(intent.Request.Subject), strconv.FormatUint(intent.Request.DeadlineMS, 10), intent.TargetSession.SessionID, int64(intent.TargetSession.Generation), intent.Turn, string(action), strconv.FormatUint(intent.Epoch, 10))
	return err
}

// beginAgentSteerAttempt is a one-way compare-and-swap. The caller rechecks
// both routes, request authority, settings and the target's open turn inside
// the same transaction before calling it. After commit, a missing host receipt
// is uncertainty, never permission to issue a new command.
func beginAgentSteerAttempt(ctx context.Context, conn *sql.Conn, intent agentSteerIntent) error {
	if conn == nil {
		return errors.New("agent steer transaction is unavailable")
	}
	product, err := wireuuid.Normalize(intent.ProductTurn)
	if err != nil || product != intent.ProductTurn || product == "00000000-0000-0000-0000-000000000000" {
		return errors.New("invalid agent steer product turn")
	}
	if err = ensureAgentSteerIntentSchema(ctx, conn); err != nil {
		return err
	}
	action, err := runtimeipc.SteerAction(intent.Delivery, intent.Turn, intent.Input)
	if err != nil {
		return err
	}
	result, err := conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_intents SET phase='attempting',product_turn_id=? WHERE request_id=? AND command_id=? AND delivery_id=? AND source_task=? AND target_task=? AND namespace=? AND runtime_instance=? AND source_session=? AND source_generation=? AND grant_id=? AND class=? AND subject_json=? AND deadline_ms=? AND target_session=? AND target_generation=? AND turn_id=? AND action_json=? AND epoch=? AND phase='prepared' AND product_turn_id IS NULL AND receipt_json IS NULL`, product, intent.Request.RequestID, intent.Command, intent.Delivery, intent.Source, intent.Target, intent.Namespace, intent.Instance, intent.Request.Session.SessionID, int64(intent.Request.Session.Generation), intent.Request.GrantID, intent.Request.Class, string(intent.Request.Subject), strconv.FormatUint(intent.Request.DeadlineMS, 10), intent.TargetSession.SessionID, int64(intent.TargetSession.Generation), intent.Turn, string(action), strconv.FormatUint(intent.Epoch, 10))
	if err != nil {
		return err
	}
	count, err := result.RowsAffected()
	if err != nil {
		return err
	}
	if count != 1 {
		return errors.New("agent steer intent changed")
	}
	return nil
}

// recordAgentSteerReceipt stores one exact host observation. The caller must
// verify the receipt's host and fence both task routes and current controller
// ownership through this transaction. A later recovery must inspect the
// original command; this function never sends or resends it.
func recordAgentSteerReceipt(ctx context.Context, conn *sql.Conn, intent agentSteerIntent, receipt runtimeipc.CommandReceipt) error {
	if conn == nil || receipt.CommandID != intent.Command {
		return errors.New("agent steer receipt identity changed")
	}
	product, err := wireuuid.Normalize(intent.ProductTurn)
	if err != nil || product != intent.ProductTurn || product == "00000000-0000-0000-0000-000000000000" {
		return errors.New("invalid agent steer product turn")
	}
	if !validAgentSteerDisposition(receipt.Disposition) {
		return errors.New("invalid agent steer receipt")
	}
	data, err := json.Marshal(receipt)
	if err != nil {
		return err
	}
	action, err := runtimeipc.SteerAction(intent.Delivery, intent.Turn, intent.Input)
	if err != nil {
		return err
	}
	result, err := conn.ExecContext(ctx, `UPDATE go_stable_agent_steer_intents SET phase='recorded',receipt_json=? WHERE request_id=? AND command_id=? AND delivery_id=? AND source_task=? AND target_task=? AND namespace=? AND runtime_instance=? AND source_session=? AND source_generation=? AND grant_id=? AND class=? AND subject_json=? AND deadline_ms=? AND target_session=? AND target_generation=? AND turn_id=? AND product_turn_id=? AND action_json=? AND epoch=? AND phase='attempting' AND receipt_json IS NULL`, string(data), intent.Request.RequestID, intent.Command, intent.Delivery, intent.Source, intent.Target, intent.Namespace, intent.Instance, intent.Request.Session.SessionID, int64(intent.Request.Session.Generation), intent.Request.GrantID, intent.Request.Class, string(intent.Request.Subject), strconv.FormatUint(intent.Request.DeadlineMS, 10), intent.TargetSession.SessionID, int64(intent.TargetSession.Generation), intent.Turn, product, string(action), strconv.FormatUint(intent.Epoch, 10))
	if err != nil {
		return err
	}
	count, err := result.RowsAffected()
	if err != nil {
		return err
	}
	if count != 1 {
		return errors.New("agent steer receipt owner changed")
	}
	return nil
}

func validAgentSteerDisposition(raw json.RawMessage) bool {
	fields, err := strictFields(raw, "state", "code", "detail", "stage", "outcome", "eventSequence")
	if err != nil {
		return false
	}
	var detail *string
	switch jsonString(fields["state"]) {
	case "recorded", "dispatchAttempted", "providerAccepted":
		return true
	case "rejected":
		return oneOf(jsonString(fields["code"]), "unknownSession", "generationMismatch", "fenced", "held", "providerRefused", "spawnFailed", "invalidAction", "requiresReplacement", "alreadyResolved", "unknownRequest", "interrupted", "capacity", "stale") && json.Unmarshal(fields["detail"], &detail) == nil && detail != nil
	case "uncertain":
		return oneOf(jsonString(fields["stage"]), "dispatchUnknown", "acceptanceUnknown", "outcomeUnknown", "answerDeliveryUnknown") && json.Unmarshal(fields["detail"], &detail) == nil && detail != nil
	case "terminal":
		outcome, err := strictFields(fields["outcome"], "kind")
		if err != nil || !oneOf(jsonString(outcome["kind"]), "completed", "cancelled", "interrupted", "refused") {
			return false
		}
		var sequence *uint64
		return json.Unmarshal(fields["eventSequence"], &sequence) == nil
	default:
		return false
	}
}
