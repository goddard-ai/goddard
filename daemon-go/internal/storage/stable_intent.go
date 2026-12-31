package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// The extra table is additive and deliberately outside the Rust migration
// sequence while the Go daemon remains experimental. A production cutover
// must coordinate pending intents with Rust rollback and schema ownership.
const stableIntentSchema = `CREATE TABLE IF NOT EXISTS go_stable_submission_intents (
 submit_command_id TEXT PRIMARY KEY,
 permit_command_id TEXT NOT NULL UNIQUE,
 task_id TEXT NOT NULL,
 runtime_instance TEXT NOT NULL,
 runtime_session_id TEXT NOT NULL,
 generation INTEGER NOT NULL,
 message_id TEXT NOT NULL,
 submission_json TEXT NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('attempting','recorded')),
 receipt_json TEXT,
 phase TEXT NOT NULL DEFAULT 'attempting' CHECK(phase IN ('prepared','attempting','cancelled')),
 UNIQUE(task_id, message_id)
)`

type StableSubmissionIntent struct {
	Submission                        StableSubmission
	RuntimeInstance, RuntimeSessionID string
	Generation                        uint64
	State, Phase                      string
	Receipt                           *runtimeipc.CommandReceipt
}

func insertStableSubmissionIntent(ctx context.Context, conn *sql.Conn, row StableLink, submission StableSubmission) error {
	return insertStableSubmissionIntentPhase(ctx, conn, row, submission, "attempting")
}

func stableIntentHasPhase(ctx context.Context, conn *sql.Conn) (bool, error) {
	rows, err := conn.QueryContext(ctx, `PRAGMA table_info(go_stable_submission_intents)`)
	if err != nil {
		return false, err
	}
	defer rows.Close()
	found := false
	for rows.Next() {
		var cid, notnull, pk int
		var name, kind string
		var defaultValue sql.NullString
		if err := rows.Scan(&cid, &name, &kind, &notnull, &defaultValue, &pk); err != nil {
			return false, err
		}
		if name == "phase" {
			found = true
		}
	}
	return found, rows.Err()
}

func ensureStableIntentSchema(ctx context.Context, conn *sql.Conn) error {
	if _, err := conn.ExecContext(ctx, stableIntentSchema); err != nil {
		return err
	}
	found, err := stableIntentHasPhase(ctx, conn)
	if err != nil {
		return err
	}
	if !found {
		_, err = conn.ExecContext(ctx, `ALTER TABLE go_stable_submission_intents ADD COLUMN phase TEXT NOT NULL DEFAULT 'attempting' CHECK(phase IN ('prepared','attempting','cancelled'))`)
	}
	return err
}

func insertStableSubmissionIntentPhase(ctx context.Context, conn *sql.Conn, row StableLink, submission StableSubmission, phase string) error {
	if !oneOf(phase, "prepared", "attempting") {
		return errors.New("invalid runtime submission phase")
	}
	if err := ensureStableIntentSchema(ctx, conn); err != nil {
		return err
	}
	if collision, err := agentSteerCommandExists(ctx, conn, submission.SubmitCommandID, submission.PermitCommandID); err != nil {
		return err
	} else if collision {
		return errors.New("runtime command identity was already used")
	}
	if collision, err := deferredCancelCommandExists(ctx, conn, submission.SubmitCommandID, submission.PermitCommandID); err != nil {
		return err
	} else if collision {
		return errors.New("runtime command identity was already used")
	}
	if collision, err := switchStopCommandExists(ctx, conn, submission.SubmitCommandID, submission.PermitCommandID); err != nil {
		return err
	} else if collision {
		return errors.New("runtime command identity was already used")
	}
	if collision, err := configCommandExists(ctx, conn, submission.SubmitCommandID, submission.PermitCommandID); err != nil {
		return err
	} else if collision {
		return errors.New("runtime command identity was already used")
	}
	var collision int
	if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_submission_intents WHERE submit_command_id IN (?,?) OR permit_command_id IN (?,?))`, submission.SubmitCommandID, submission.PermitCommandID, submission.SubmitCommandID, submission.PermitCommandID).Scan(&collision); err != nil {
		return err
	}
	if collision != 0 {
		return errors.New("runtime command identity was already used")
	}
	encoded, err := json.Marshal(submission)
	if err != nil {
		return err
	}
	_, err = conn.ExecContext(ctx, `INSERT INTO go_stable_submission_intents(submit_command_id,permit_command_id,task_id,runtime_instance,runtime_session_id,generation,message_id,submission_json,state,phase) VALUES(?,?,?,?,?,?,?,?, 'attempting',?)`, submission.SubmitCommandID, submission.PermitCommandID, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, submission.MessageID, string(encoded), phase)
	return err
}

func recordStableSubmissionReceipt(ctx context.Context, conn *sql.Conn, taskID, commandID string, receipt runtimeipc.CommandReceipt) error {
	if err := ensureStableIntentSchema(ctx, conn); err != nil {
		return err
	}
	data, err := json.Marshal(receipt)
	if err != nil {
		return err
	}
	result, err := conn.ExecContext(ctx, `UPDATE go_stable_submission_intents SET state='recorded',receipt_json=? WHERE task_id=? AND submit_command_id=? AND phase='attempting'`, string(data), taskID, commandID)
	if err != nil {
		return err
	}
	count, err := result.RowsAffected()
	if err != nil {
		return err
	}
	if count != 1 {
		return errors.New("runtime submission intent changed")
	}
	return nil
}

// LoadStableSubmissionIntent returns the exact recorded delivery and any host
// receipt. A missing receipt is ambiguous and never authorizes a resend.
func LoadStableSubmissionIntent(ctx context.Context, conn *sql.Conn, taskID, commandID string) (*StableSubmissionIntent, error) {
	task, err := wireuuid.Normalize(taskID)
	if err != nil {
		return nil, err
	}
	command, err := wireuuid.Normalize(commandID)
	if err != nil {
		return nil, err
	}
	var present bool
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_submission_intents')`).Scan(&present); err != nil {
		return nil, err
	}
	if !present {
		return nil, nil
	}
	hasPhase, err := stableIntentHasPhase(ctx, conn)
	if err != nil {
		return nil, err
	}
	phaseColumn := "'attempting'"
	if hasPhase {
		phaseColumn = "phase"
	}
	var encoded string
	var receipt sql.NullString
	var item StableSubmissionIntent
	err = conn.QueryRowContext(ctx, `SELECT submission_json,runtime_instance,runtime_session_id,generation,state,receipt_json,`+phaseColumn+` FROM go_stable_submission_intents WHERE task_id=? AND submit_command_id=?`, task, command).Scan(&encoded, &item.RuntimeInstance, &item.RuntimeSessionID, &item.Generation, &item.State, &receipt, &item.Phase)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if json.Unmarshal([]byte(encoded), &item.Submission) != nil || item.Submission.SubmitCommandID != command || !oneOf(item.State, "attempting", "recorded") || !oneOf(item.Phase, "prepared", "attempting", "cancelled") {
		return nil, errors.New("invalid runtime submission intent")
	}
	if receipt.Valid {
		var value runtimeipc.CommandReceipt
		if json.Unmarshal([]byte(receipt.String), &value) != nil || value.CommandID != command || !json.Valid(value.Disposition) {
			return nil, errors.New("invalid recorded runtime receipt")
		}
		item.Receipt = &value
	}
	if (item.State == "recorded") != (item.Receipt != nil) || (item.Phase != "attempting" && item.Receipt != nil) {
		return nil, errors.New("inconsistent runtime submission intent")
	}
	return &item, nil
}

// ReconcileSubmission queries the original command identity on the same host.
// A missing receipt remains ambiguous; this method never resends the command.
// Reattachment must first reconcile the runtime session and its ownership.
func (a *ManagedStableAttachment) ReconcileSubmission(ctx context.Context, commandID string) (*StableSubmissionIntent, error) {
	command, err := wireuuid.Normalize(commandID)
	if err != nil {
		return nil, err
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.manager == nil || a.attachment == nil || a.stream == nil {
		return nil, errors.New("stable runtime attachment is closed")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return nil, errors.New("stable runtime attachment was replaced")
	}
	attachment := a.attachment
	attachment.mu.Lock()
	defer attachment.mu.Unlock()
	if attachment.stopped {
		return nil, errors.New("stable runtime attachment is stopped")
	}
	attachment.live.writeMu.Lock()
	defer attachment.live.writeMu.Unlock()
	conn, err := attachment.live.db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	defer conn.Close()
	row, err := LoadStableLink(ctx, conn, a.taskID)
	if err != nil {
		return nil, err
	}
	if row == nil || *row != attachment.row {
		return nil, errors.New("stable runtime attachment owner changed")
	}
	intent, err := LoadStableSubmissionIntent(ctx, conn, a.taskID, command)
	if err != nil {
		return nil, err
	}
	if intent == nil {
		return nil, errors.New("runtime submission intent is unavailable")
	}
	if intent.RuntimeInstance != row.RuntimeInstance || intent.RuntimeSessionID != row.RuntimeSessionID || intent.Generation != row.Generation {
		return nil, errors.New("runtime submission belongs to another owner")
	}
	if intent.Phase != "attempting" {
		return intent, nil
	}
	receipt, err := a.stream.Command(ctx, command)
	if err != nil {
		return nil, err
	}
	if receipt == nil {
		return intent, nil
	}
	if err = recordStableSubmissionReceipt(ctx, conn, a.taskID, command, *receipt); err != nil {
		return nil, err
	}
	intent.State = "recorded"
	intent.Receipt = receipt
	return intent, nil
}

// ListStableSubmissionIntents discovers a task's durable command identities.
// Payloads can contain private prompt text and must stay within the daemon.
func ListStableSubmissionIntents(ctx context.Context, conn *sql.Conn, taskID string) ([]StableSubmissionIntent, error) {
	task, err := wireuuid.Normalize(taskID)
	if err != nil {
		return nil, err
	}
	var present bool
	if err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_submission_intents')`).Scan(&present); err != nil {
		return nil, err
	}
	if !present {
		return []StableSubmissionIntent{}, nil
	}
	rows, err := conn.QueryContext(ctx, `SELECT submit_command_id FROM go_stable_submission_intents WHERE task_id=? ORDER BY rowid`, task)
	if err != nil {
		return nil, err
	}
	var ids []string
	for rows.Next() {
		var id string
		if err = rows.Scan(&id); err != nil {
			_ = rows.Close()
			return nil, err
		}
		ids = append(ids, id)
	}
	if err = rows.Err(); err != nil {
		_ = rows.Close()
		return nil, err
	}
	if err = rows.Close(); err != nil {
		return nil, err
	}
	intents := make([]StableSubmissionIntent, 0, len(ids))
	for _, id := range ids {
		item, err := LoadStableSubmissionIntent(ctx, conn, task, id)
		if err != nil {
			return nil, err
		}
		if item == nil {
			return nil, errors.New("runtime submission intent changed")
		}
		intents = append(intents, *item)
	}
	return intents, nil
}

// A host-confirmed held delivery is safe to queue behind; an absent,
// dispatch-attempted or uncertain receipt is not evidence of acceptance.
func stableIntentAmbiguous(intent StableSubmissionIntent) bool {
	if intent.Phase == "cancelled" {
		return false
	}
	if intent.Receipt == nil {
		return true
	}
	fields, err := strictFields(intent.Receipt.Disposition, "state", "outcome", "code", "detail")
	if err != nil {
		return true
	}
	switch jsonString(fields["state"]) {
	case "dispatchPending", "providerAccepted":
		return false
	case "rejected":
		var code, detail string
		return json.Unmarshal(fields["code"], &code) != nil || code == "" || json.Unmarshal(fields["detail"], &detail) != nil
	case "terminal":
		outcome, err := strictFields(fields["outcome"], "kind")
		return err != nil || !oneOf(jsonString(outcome["kind"]), "completed", "cancelled", "interrupted", "refused")
	default:
		return true
	}
}

func ensureNoAmbiguousStableIntents(ctx context.Context, conn *sql.Conn, taskID string, current *StableLink) error {
	return ensureNoAmbiguousStableIntentsExcept(ctx, conn, taskID, current, "")
}

func ensureNoAmbiguousStableIntentsExcept(ctx context.Context, conn *sql.Conn, taskID string, current *StableLink, except string) error {
	stopped, err := hasStoppedHostHolds(ctx, conn, taskID)
	if err != nil {
		return err
	}
	if stopped {
		return errors.New("stopped host-held submission requires reconciliation")
	}
	if err := ensureNoPendingSwitchStop(ctx, conn, taskID); err != nil {
		return err
	}
	if err := ensureNoAmbiguousStableConfig(ctx, conn, taskID, current); err != nil {
		return err
	}
	return ensureNoAmbiguousStableSubmissionsExcept(ctx, conn, taskID, current, except)
}

func ensureNoAmbiguousStableSubmissionsExcept(ctx context.Context, conn *sql.Conn, taskID string, current *StableLink, except string) error {
	intents, err := ListStableSubmissionIntents(ctx, conn, taskID)
	if err != nil {
		return err
	}
	for _, intent := range intents {
		if intent.Submission.SubmitCommandID == except || intent.Phase == "cancelled" {
			continue
		}
		if stableIntentAmbiguous(intent) {
			return errors.New("earlier runtime submission requires reconciliation")
		}
		fields, _ := strictFields(intent.Receipt.Disposition, "state")
		state := jsonString(fields["state"])
		sameOwner := current != nil && intent.RuntimeInstance == current.RuntimeInstance && intent.RuntimeSessionID == current.RuntimeSessionID && intent.Generation == current.Generation
		if !sameOwner && oneOf(state, "dispatchPending", "providerAccepted") {
			return errors.New("earlier runtime owner requires reconciliation")
		}
	}
	return nil
}

// reconcileStableIntents queries existing receipts for the turns that ended
// in a live page, or all outstanding intents on reattachment (nil endedTurns).
// Never resend a command or query a different host incarnation.
func (m *StableRuntimeManager) reconcileStableIntents(ctx context.Context, stream *runtimeipc.Client, expected StableLink, endedTurns map[string]bool) error {
	m.live.writeMu.Lock()
	defer m.live.writeMu.Unlock()
	conn, err := m.live.db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	row, err := LoadStableLink(ctx, conn, expected.SessionID)
	if err != nil {
		return err
	}
	if row == nil || *row != expected {
		return errors.New("stable runtime attachment owner changed")
	}
	if endedTurns == nil {
		if err = reconcileStableConfigIntents(ctx, conn, stream, expected); err != nil {
			return err
		}
	}
	intents, err := ListStableSubmissionIntents(ctx, conn, expected.SessionID)
	if err != nil {
		return err
	}
	for _, intent := range intents {
		if endedTurns != nil && (!endedTurns[intent.Submission.RuntimeTurnID] || !stableIntentAmbiguous(intent)) {
			continue
		}
		if intent.Phase != "attempting" {
			continue
		}
		if intent.Receipt != nil {
			fields, err := strictFields(intent.Receipt.Disposition, "state")
			if err == nil && !stableIntentAmbiguous(intent) && oneOf(jsonString(fields["state"]), "rejected", "terminal") {
				continue
			}
		}
		if intent.RuntimeInstance != expected.RuntimeInstance || intent.RuntimeSessionID != expected.RuntimeSessionID || intent.Generation != expected.Generation {
			continue
		}
		receipt, err := stream.Command(ctx, intent.Submission.SubmitCommandID)
		if err != nil {
			return err
		}
		if receipt != nil {
			if err = recordStableSubmissionReceipt(ctx, conn, expected.SessionID, intent.Submission.SubmitCommandID, *receipt); err != nil {
				return err
			}
		}
	}
	return nil
}

// FindBossDispatchSubmission reads the durable submission correlated to a
// ticket. Receipts must still be validated against the current runtime owner.
func FindBossDispatchSubmission(ctx context.Context, conn *sql.Conn, task string, identity BossDispatchIdentity) (*StableSubmissionIntent, error) {
	items, err := ListStableSubmissionIntents(ctx, conn, task)
	if err != nil {
		return nil, err
	}
	var result *StableSubmissionIntent
	for _, item := range items {
		if item.Submission.BossDispatch == nil || item.Submission.BossDispatch.Generation != identity.Generation {
			continue
		}
		if *item.Submission.BossDispatch != identity {
			return nil, errors.New("Boss ticket changed after a submission was recorded")
		}
		if result != nil {
			return nil, errors.New("multiple provider submissions match the Boss dispatch")
		}
		copy := item
		result = &copy
	}
	return result, nil
}
