package storage

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// StableSubmission identifies a previously persisted prompt and the exact
// provider delivery. Command IDs must be unique across the runtime host.
// An earlier attempt must be reconciled rather than assigned new IDs.
type StableSubmission struct {
	MessageID, ProductTurnID         string
	DeliveryID, RuntimeTurnID        string
	PermitCommandID, SubmitCommandID string
	Input, RuntimeMode               string
}

// SubmitSavedPrompt sends a prompt already committed to the task transcript.
// It records the command intent before host contact. The caller must record
// the prompt, publish client events and coordinate all task lifecycles. The
// intent store is experimental and Rust does not reconcile its pending rows.
// A cancellation in progress holds dispatch until its terminal event; an
// unconfirmed command stops this attachment for explicit reconciliation.
func (a *ManagedStableAttachment) SubmitSavedPrompt(ctx context.Context, submission StableSubmission) (runtimeipc.CommandReceipt, error) {
	a.mu.Lock()
	defer a.mu.Unlock()
	return a.submitSavedPromptLocked(ctx, submission, false)
}

func (a *ManagedStableAttachment) submitSavedPromptLocked(ctx context.Context, submission StableSubmission, precommitted bool) (runtimeipc.CommandReceipt, error) {
	var empty runtimeipc.CommandReceipt
	ids := []*string{&submission.MessageID, &submission.ProductTurnID, &submission.DeliveryID, &submission.RuntimeTurnID, &submission.PermitCommandID, &submission.SubmitCommandID}
	for _, value := range ids {
		id, err := wireuuid.Normalize(*value)
		if err != nil {
			return empty, err
		}
		*value = id
	}
	if submission.PermitCommandID == submission.SubmitCommandID {
		return empty, errors.New("runtime command identities must differ")
	}
	if a.closed || a.manager == nil || a.attachment == nil || a.owner == nil {
		return empty, errors.New("stable runtime attachment is closed")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return empty, errors.New("stable runtime attachment was replaced")
	}
	attachment := a.attachment
	attachment.mu.Lock()
	defer attachment.mu.Unlock()
	if attachment.stopped || attachment.gate.terminated {
		return empty, errors.New("stable runtime attachment is stopped")
	}
	if _, exists := a.submissions[submission.SubmitCommandID]; exists {
		return empty, errors.New("runtime submission was already attempted")
	}
	if _, exists := a.submissions[submission.PermitCommandID]; exists {
		return empty, errors.New("runtime permission identity was already used")
	}
	live := attachment.live
	live.writeMu.Lock()
	defer live.writeMu.Unlock()
	live.mu.Lock()
	track := live.updates[a.taskID]
	if track == nil || track.reserved || track.dirty || track.cold || track.missingDetail || track.ephemeral || track.baseline == nil {
		live.mu.Unlock()
		return empty, ErrSessionWriteConflict
	}
	if !precommitted {
		input, err := providerSwitchInput(live.sessions[a.taskID], submission.Input)
		if err != nil {
			live.mu.Unlock()
			return empty, err
		}
		submission.Input = input
	}
	if precommitted {
		snapshot := live.sessions[a.taskID]
		var turns []map[string]json.RawMessage
		if track.columns.ArchivedAt != nil || metadataBool(snapshot, "boss_managed") || submission.RuntimeMode == "" || jsonString(snapshot["runtime_mode"]) != submission.RuntimeMode || json.Unmarshal(snapshot["turns"], &turns) != nil || len(turns) == 0 || jsonString(turns[len(turns)-1]["id"]) != submission.ProductTurnID || jsonString(turns[len(turns)-1]["status"]) != "running" {
			live.mu.Unlock()
			return empty, errors.New("prepared prompt is no longer eligible for dispatch")
		}
	}
	var messages []map[string]json.RawMessage
	if json.Unmarshal(live.sessions[a.taskID]["messages"], &messages) != nil {
		live.mu.Unlock()
		return empty, errors.New("invalid saved prompt transcript")
	}
	found := false
	for _, message := range messages {
		if jsonString(message["id"]) == submission.MessageID && jsonString(message["turn_id"]) == submission.ProductTurnID && jsonString(message["role"]) == "user" {
			found = true
			break
		}
	}
	if !found {
		live.mu.Unlock()
		return empty, errors.New("runtime submission has no saved prompt")
	}
	baseline := *track.baseline
	track.reserved = true
	live.mu.Unlock()
	defer func() { live.mu.Lock(); track.reserved = false; live.mu.Unlock() }()
	conn, err := live.db.Conn(ctx)
	if err != nil {
		attachment.stopped = true
		return empty, err
	}
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		_ = conn.Close()
		attachment.stopped = true
		return empty, err
	}
	defer func() { _, _ = conn.ExecContext(context.Background(), "ROLLBACK"); _ = conn.Close() }()
	stored, err := LoadStableLink(ctx, conn, a.taskID)
	if err != nil {
		attachment.stopped = true
		return empty, err
	}
	if stored == nil || *stored != attachment.row {
		attachment.stopped = true
		return empty, errors.New("stable runtime attachment owner changed")
	}
	currentBaseline, err := sessionBaselineInTransaction(ctx, conn, a.taskID)
	if err != nil {
		attachment.stopped = true
		return empty, err
	}
	if currentBaseline.digest != baseline.digest {
		attachment.stopped = true
		return empty, ErrSessionWriteConflict
	}
	if precommitted {
		intent, err := LoadStableSubmissionIntent(ctx, conn, a.taskID, submission.SubmitCommandID)
		if err != nil {
			return empty, err
		}
		if intent == nil || intent.State != "attempting" || intent.Phase != "prepared" || intent.Receipt != nil || intent.Submission != submission || intent.RuntimeInstance != attachment.row.RuntimeInstance || intent.RuntimeSessionID != attachment.row.RuntimeSessionID || intent.Generation != attachment.row.Generation {
			return empty, errors.New("prepared runtime submission changed")
		}
		if err = ensureNoAmbiguousStableIntentsExcept(ctx, conn, a.taskID, &attachment.row, submission.SubmitCommandID); err != nil {
			return empty, err
		}
		result, err := conn.ExecContext(ctx, `UPDATE go_stable_submission_intents SET phase='attempting' WHERE task_id=? AND submit_command_id=? AND phase='prepared' AND state='attempting' AND receipt_json IS NULL`, a.taskID, submission.SubmitCommandID)
		if err != nil {
			return empty, err
		}
		count, err := result.RowsAffected()
		if err != nil {
			return empty, err
		}
		if count != 1 {
			return empty, errors.New("prepared runtime submission changed")
		}
	} else {
		if err = ensureNoAmbiguousStableIntents(ctx, conn, a.taskID, &attachment.row); err != nil {
			return empty, err
		}
		if err = insertStableSubmissionIntent(ctx, conn, attachment.row, submission); err != nil {
			return empty, err
		}
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		attachment.stopped = true
		return empty, err
	}
	if a.submissions == nil {
		a.submissions = make(map[string]struct{})
	}
	a.submissions[submission.SubmitCommandID] = struct{}{}
	a.submissions[submission.PermitCommandID] = struct{}{}
	ref := &runtimeipc.SessionRef{SessionID: attachment.row.RuntimeSessionID, Generation: attachment.row.Generation}
	closed := len(attachment.gate.inherited) > 0 || len(attachment.gate.cancelling) > 0
	if closed {
		attachment.gate.releasePending = true
	} else {
		permit, err := a.owner.Execute(ctx, submission.PermitCommandID, ref, json.RawMessage(`{"op":"permitDispatch"}`))
		if err != nil {
			attachment.stopped = true
			return empty, err
		}
		fields, parseErr := strictFields(permit.Disposition, "state", "outcome")
		outcome, outcomeErr := strictFields(fields["outcome"], "kind")
		if parseErr != nil || outcomeErr != nil || jsonString(fields["state"]) != "terminal" || jsonString(outcome["kind"]) != "completed" {
			attachment.stopped = true
			return empty, errors.New("runtime dispatch permission requires reconciliation")
		}
		attachment.gate.releasePending = false
	}
	action, err := json.Marshal(map[string]any{"op": "submit", "deliveryId": submission.DeliveryID, "turnId": submission.RuntimeTurnID, "input": submission.Input})
	if err != nil {
		attachment.stopped = true
		return empty, err
	}
	attachment.gate.active = submission.RuntimeTurnID
	receipt, err := a.owner.Execute(ctx, submission.SubmitCommandID, ref, action)
	if err != nil {
		attachment.stopped = true
		return empty, err
	}
	receivedID, idErr := wireuuid.Normalize(receipt.CommandID)
	if idErr != nil || receivedID != submission.SubmitCommandID {
		attachment.stopped = true
		return empty, errors.New("runtime submission receipt identity mismatch")
	}
	fields, err := strictFields(receipt.Disposition, "state")
	state := jsonString(fields["state"])
	if err != nil || !oneOf(state, "recorded", "dispatchPending", "dispatchAttempted", "providerAccepted", "rejected", "terminal", "uncertain") || (!closed && state == "dispatchPending") {
		attachment.stopped = true
		return empty, errors.New("runtime submission outcome requires reconciliation")
	}
	if err = recordStableSubmissionReceipt(ctx, conn, a.taskID, submission.SubmitCommandID, receipt); err != nil {
		attachment.stopped = true
		return empty, err
	}
	return receipt, nil
}
