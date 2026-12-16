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
 UNIQUE(task_id, message_id)
)`

type StableSubmissionIntent struct {
	Submission                        StableSubmission
	RuntimeInstance, RuntimeSessionID string
	Generation                        uint64
	State                             string
	Receipt                           *runtimeipc.CommandReceipt
}

func insertStableSubmissionIntent(ctx context.Context, conn *sql.Conn, row StableLink, submission StableSubmission) error {
	if _, err := conn.ExecContext(ctx, stableIntentSchema); err != nil {
		return err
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
	_, err = conn.ExecContext(ctx, `INSERT INTO go_stable_submission_intents(submit_command_id,permit_command_id,task_id,runtime_instance,runtime_session_id,generation,message_id,submission_json,state) VALUES(?,?,?,?,?,?,?,?, 'attempting')`, submission.SubmitCommandID, submission.PermitCommandID, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation, submission.MessageID, string(encoded))
	return err
}

func recordStableSubmissionReceipt(ctx context.Context, conn *sql.Conn, taskID, commandID string, receipt runtimeipc.CommandReceipt) error {
	data, err := json.Marshal(receipt)
	if err != nil {
		return err
	}
	result, err := conn.ExecContext(ctx, `UPDATE go_stable_submission_intents SET state='recorded',receipt_json=? WHERE task_id=? AND submit_command_id=?`, string(data), taskID, commandID)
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
	var encoded string
	var receipt sql.NullString
	var item StableSubmissionIntent
	err = conn.QueryRowContext(ctx, `SELECT submission_json,runtime_instance,runtime_session_id,generation,state,receipt_json FROM go_stable_submission_intents WHERE task_id=? AND submit_command_id=?`, task, command).Scan(&encoded, &item.RuntimeInstance, &item.RuntimeSessionID, &item.Generation, &item.State, &receipt)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if json.Unmarshal([]byte(encoded), &item.Submission) != nil || item.Submission.SubmitCommandID != command || !oneOf(item.State, "attempting", "recorded") {
		return nil, errors.New("invalid runtime submission intent")
	}
	if receipt.Valid {
		var value runtimeipc.CommandReceipt
		if json.Unmarshal([]byte(receipt.String), &value) != nil || value.CommandID != command || !json.Valid(value.Disposition) {
			return nil, errors.New("invalid recorded runtime receipt")
		}
		item.Receipt = &value
	}
	if (item.State == "recorded") != (item.Receipt != nil) {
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
