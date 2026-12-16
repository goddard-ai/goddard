package storage

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// StableSubmission identifies a previously persisted prompt and the exact
// provider delivery. Before calling SubmitSavedPrompt, the lifecycle owner
// must durably retain this entire value, including both command IDs and input.
// Command IDs must be unique across the host, and any earlier attempt must be
// reconciled instead of receiving new IDs after a crash.
// The Go daemon does not yet provide that durable intent owner.
type StableSubmission struct {
	MessageID, ProductTurnID         string
	DeliveryID, RuntimeTurnID        string
	PermitCommandID, SubmitCommandID string
	Input                            string
}

// SubmitSavedPrompt sends a prompt already committed to the task transcript.
// It does not record the prompt, publish client events, or persist the command
// intent. The caller must own those steps and coordinate all task lifecycles.
// A cancellation in progress holds dispatch until its terminal event; an
// unconfirmed command stops this attachment for explicit reconciliation.
func (a *ManagedStableAttachment) SubmitSavedPrompt(ctx context.Context, submission StableSubmission) (runtimeipc.CommandReceipt, error) {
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
	a.mu.Lock()
	defer a.mu.Unlock()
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
	stored, err := LoadStableLink(ctx, conn, a.taskID)
	if err != nil {
		_ = conn.Close()
		attachment.stopped = true
		return empty, err
	}
	if stored == nil || *stored != attachment.row {
		_ = conn.Close()
		attachment.stopped = true
		return empty, errors.New("stable runtime attachment owner changed")
	}
	currentBaseline, err := sessionBaselineInTransaction(ctx, conn, a.taskID)
	_ = conn.Close()
	if err != nil {
		attachment.stopped = true
		return empty, err
	}
	if currentBaseline.digest != baseline.digest {
		attachment.stopped = true
		return empty, ErrSessionWriteConflict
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
	receipt, err := a.owner.Execute(ctx, submission.SubmitCommandID, ref, action)
	if err != nil {
		attachment.stopped = true
		return empty, err
	}
	fields, err := strictFields(receipt.Disposition, "state")
	state := jsonString(fields["state"])
	if err != nil || !oneOf(state, "recorded", "dispatchPending", "dispatchAttempted", "providerAccepted", "rejected", "terminal", "uncertain") || (!closed && state == "dispatchPending") {
		attachment.stopped = true
		return empty, errors.New("runtime submission outcome requires reconciliation")
	}
	return receipt, nil
}
