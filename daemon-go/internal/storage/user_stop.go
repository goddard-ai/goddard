package storage

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// StopLabels are localized notice strings supplied by the daemon's locale owner.
type StopLabels struct{ Stopped, BeforeStart string }

// RecordUserStop persists the same transcript transition as the daemon's
// TurnCancelled event. Its caller must hold the task lifecycle owner and
// publish the corresponding client event separately.
func (s *LiveSessions) RecordUserStop(ctx context.Context, taskID string, now uint64, labels StopLabels, newID func() (string, error)) error {
	return s.recordUserStop(ctx, taskID, now, labels, newID, nil, 0, nil)
}

func (s *LiveSessions) recordUserStop(ctx context.Context, taskID string, now uint64, labels StopLabels, newID func() (string, error), route *StableLink, epoch uint64, resourceStop func(context.Context, *sql.Conn, map[string]json.RawMessage) error) error {
	var err error
	taskID, err = wireuuid.Normalize(taskID)
	if err != nil {
		return err
	}
	snapshot, columns, err := s.BeginSessionUpdate(ctx, taskID)
	if err != nil {
		return err
	}
	updated, candidate, err := projectUserStop(columns, snapshot, now, labels, newID)
	if err != nil {
		return err
	}
	change := LiveSessionChange{Expected: snapshot, Candidate: candidate, Columns: updated, certifyRoute: route, certifyEpoch: epoch}
	return s.applySessionChanges(ctx, []LiveSessionChange{change}, nil, func(ctx context.Context, conn *sql.Conn) error {
		if resourceStop != nil {
			if err := resourceStop(ctx, conn, snapshot); err != nil {
				return err
			}
		}
		var present bool
		if err := conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='go_stable_submission_intents')`).Scan(&present); err != nil || !present {
			return err
		}
		if err := ensureStableIntentSchema(ctx, conn); err != nil {
			return err
		}
		_, err := conn.ExecContext(ctx, `UPDATE go_stable_submission_intents SET phase='cancelled' WHERE task_id=? AND phase='prepared' AND state='attempting' AND receipt_json IS NULL`, taskID)
		return err
	})
}

func projectUserStop(columns SessionColumns, session map[string]json.RawMessage, now uint64, labels StopLabels, newID func() (string, error)) (SessionColumns, map[string]json.RawMessage, error) {
	columns = cloneColumns(columns)
	candidate := cloneSession(session)
	fail := func(err error) (SessionColumns, map[string]json.RawMessage, error) { return columns, nil, err }
	if !sessionDetailLoaded(candidate) {
		return fail(errors.New("user stop requires a loaded task"))
	}
	var turns, messages, blocks []map[string]json.RawMessage
	if json.Unmarshal(candidate["turns"], &turns) != nil || json.Unmarshal(candidate["messages"], &messages) != nil {
		return fail(errors.New("invalid task transcript"))
	}
	if raw := candidate["transcript_blocks"]; len(raw) > 0 && json.Unmarshal(raw, &blocks) != nil {
		return fail(errors.New("invalid task transcript blocks"))
	}
	if len(turns) > 0 && jsonString(turns[len(turns)-1]["status"]) == "running" {
		turn := turns[len(turns)-1]
		turnID := jsonString(turn["id"])
		if _, err := wireuuid.Normalize(turnID); err != nil {
			return fail(err)
		}
		hasAssistant := false
		for _, message := range messages {
			if jsonString(message["turn_id"]) == turnID && jsonString(message["role"]) == "assistant" {
				hasAssistant = true
				break
			}
		}
		if !hasAssistant {
			if newID == nil {
				return fail(errors.New("user stop notice identity is unavailable"))
			}
			id, err := newID()
			if err != nil {
				return fail(err)
			}
			id, err = wireuuid.Normalize(id)
			if err != nil {
				return fail(err)
			}
			for _, message := range messages {
				if jsonString(message["id"]) == id {
					return fail(errors.New("duplicate user stop notice identity"))
				}
			}
			var started bool
			_ = json.Unmarshal(turn["provider_turn_started"], &started)
			text := labels.BeforeStart
			if started {
				text = labels.Stopped
			}
			if text == "" {
				return fail(errors.New("localized user stop notice is unavailable"))
			}
			encoded, _ := json.Marshal(map[string]any{"id": id, "turn_id": turnID, "role": "assistant", "content": text, "notice": map[string]any{"type": "status", "kind": "stopped"}, "created_at": now, "streaming": false})
			var notice map[string]json.RawMessage
			_ = json.Unmarshal(encoded, &notice)
			messages = append(messages, notice)
		}
		turn["status"] = json.RawMessage(`"interrupted"`)
		turn["interruption"] = json.RawMessage(`"you"`)
		turn["completed_at"], _ = json.Marshal(now)
		columns.LastReplyAt = clonePtr(&now)
		candidate["last_reply_at"], _ = json.Marshal(now)
	}
	for _, message := range messages {
		message["streaming"] = json.RawMessage("false")
	}
	for _, block := range blocks {
		activities, err := stableBlockActivities(block)
		if err != nil {
			return fail(err)
		}
		for _, item := range activities {
			item["complete"] = json.RawMessage("true")
			if raw := bytes.TrimSpace(item["reasoning"]); len(raw) > 0 && !bytes.Equal(raw, []byte("null")) {
				var reasoning map[string]json.RawMessage
				if json.Unmarshal(raw, &reasoning) != nil || reasoning == nil {
					return fail(errors.New("invalid reasoning block"))
				}
				reasoning["finished_at_ms"], _ = json.Marshal(now * 1000)
				item["reasoning"], _ = json.Marshal(reasoning)
			}
		}
		stableSetBlockActivities(block, activities)
	}
	columns.Status = "idle"
	columns.UpdatedAt = now
	candidate["status"], _ = json.Marshal(columns.Status)
	candidate["updated_at"], _ = json.Marshal(now)
	candidate["messages"], _ = json.Marshal(messages)
	candidate["turns"], _ = json.Marshal(turns)
	if blocks != nil {
		candidate["transcript_blocks"], _ = json.Marshal(blocks)
	}
	return columns, candidate, nil
}

// Stop records a user interruption under the managed lifecycle gate, after
// contacting the host when a runtime turn is known. Even if that host contact
// is uncertain, the user Stop is persisted and agent queue delivery is held.
// Client publication is owned by the caller.
func (a *ManagedStableAttachment) Stop(ctx context.Context, runtimeTurnID, commandID string, now uint64, labels StopLabels, newID func() (string, error)) (runtimeipc.CommandReceipt, error) {
	a.mu.Lock()
	defer a.mu.Unlock()
	return a.stopLocked(ctx, runtimeTurnID, commandID, now, labels, newID, nil)
}

// StopCurrent targets the runtime turn last submitted or observed by this
// attachment. Reattachment restores it from the host inventory.
func (a *ManagedStableAttachment) StopCurrent(ctx context.Context, commandID string, now uint64, labels StopLabels, newID func() (string, error)) (runtimeipc.CommandReceipt, error) {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.attachment == nil {
		return runtimeipc.CommandReceipt{}, errors.New("stable runtime attachment is closed")
	}
	a.attachment.mu.Lock()
	turn := a.attachment.gate.active
	a.attachment.mu.Unlock()
	return a.stopLocked(ctx, turn, commandID, now, labels, newID, nil)
}

// StopCurrentAndNotify invokes notify under the lifecycle gate after the Stop
// persistence attempt, even if that attempt fails. It is not invoked if the
// attachment has already lost authority before cancellation starts.
func (a *ManagedStableAttachment) StopCurrentAndNotify(ctx context.Context, commandID string, now uint64, labels StopLabels, newID func() (string, error), notify func(error)) (runtimeipc.CommandReceipt, error) {
	if notify == nil {
		return runtimeipc.CommandReceipt{}, errors.New("user stop notification is unavailable")
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.attachment == nil {
		return runtimeipc.CommandReceipt{}, errors.New("stable runtime attachment is closed")
	}
	a.attachment.mu.Lock()
	turn := a.attachment.gate.active
	a.attachment.mu.Unlock()
	return a.stopLocked(ctx, turn, commandID, now, labels, newID, notify)
}

// TaskID returns this attachment's immutable task identity.
func (a *ManagedStableAttachment) TaskID() string { return a.taskID }

// ResumeAgentQueueAfterUserSteer releases the local Stop hold after a
// validated user steer. The caller must own the corresponding runtime route.
func (a *ManagedStableAttachment) ResumeAgentQueueAfterUserSteer() error {
	if a == nil {
		return errors.New("stable runtime attachment is closed")
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.manager == nil || a.attachment == nil {
		return errors.New("stable runtime attachment is closed")
	}
	a.attachment.mu.Lock()
	stopped := a.attachment.stopped || a.attachment.gate.terminated
	a.attachment.mu.Unlock()
	if stopped {
		return errors.New("stable runtime attachment is stopped")
	}
	a.manager.mu.Lock()
	defer a.manager.mu.Unlock()
	if a.manager.attachments[a.taskID] != a {
		return errors.New("stable runtime attachment was replaced")
	}
	delete(a.manager.agentUserStops, a.taskID)
	return nil
}

func (a *ManagedStableAttachment) stopLocked(ctx context.Context, runtimeTurnID, commandID string, now uint64, labels StopLabels, newID func() (string, error), notify func(error)) (runtimeipc.CommandReceipt, error) {
	var receipt runtimeipc.CommandReceipt
	if a.closed || a.manager == nil || a.attachment == nil || a.owner == nil {
		return receipt, errors.New("stable runtime attachment is closed")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	if current {
		if a.manager.agentUserStops == nil {
			a.manager.agentUserStops = make(map[string]bool)
		}
		a.manager.agentUserStops[a.taskID] = true
	}
	a.manager.mu.Unlock()
	if !current {
		return receipt, errors.New("stable runtime attachment was replaced")
	}
	var deferred *StableSubmissionIntent
	var untracked bool
	if a.stream != nil {
		snapshot, _, err := a.attachment.live.BeginSessionUpdate(ctx, a.taskID)
		if err != nil {
			return receipt, err
		}
		conn, err := a.attachment.live.db.Conn(ctx)
		if err != nil {
			return receipt, err
		}
		deferred, err = candidateDeferredCancel(ctx, conn, a.attachment.row, snapshot, runtimeTurnID)
		if err == nil && deferred == nil && runtimeTurnID != "" {
			untracked, err = isUntrackedStableTurn(ctx, conn, a.attachment.row, runtimeTurnID)
		}
		_ = conn.Close()
		if err != nil {
			return receipt, err
		}
		if deferred != nil {
			runtimeTurnID = deferred.Submission.RuntimeTurnID
		}
		if untracked {
			a.attachment.mu.Lock()
			_, inherited := a.attachment.gate.inherited[runtimeTurnID]
			ambiguous := len(a.attachment.gate.inherited) > 1
			known := a.attachment.gate.active == runtimeTurnID || (inherited && len(a.attachment.gate.inherited) == 1)
			a.attachment.mu.Unlock()
			if ambiguous {
				return receipt, errors.New("untracked runtime turn is ambiguous")
			}
			turns, e := a.deferredOpenTurns(ctx, a.attachment.row)
			if e != nil && !known {
				return receipt, errors.New("untracked runtime turn requires reconciliation")
			}
			if e == nil && (len(turns) > 1 || (len(turns) == 1 && turns[0] != runtimeTurnID) || (len(turns) == 0 && !known)) {
				return receipt, errors.New("untracked runtime turn is ambiguous")
			}
		}
	}
	var cancelErr error
	if runtimeTurnID != "" && deferred == nil && !untracked {
		var attempted bool
		receipt, attempted, cancelErr = a.cancelTurnLocked(ctx, runtimeTurnID, commandID)
		if cancelErr != nil && !attempted {
			return receipt, cancelErr
		}
	} else {
		attachment := a.attachment
		attachment.mu.Lock()
		if attachment.stopped || attachment.gate.terminated {
			attachment.mu.Unlock()
			return receipt, errors.New("stable runtime attachment is stopped")
		}
		attachment.live.writeMu.Lock()
		validationCtx := ctx
		if deferred != nil || untracked {
			validationCtx = context.WithoutCancel(ctx)
		}
		conn, err := attachment.live.db.Conn(validationCtx)
		if err != nil {
			attachment.live.writeMu.Unlock()
			attachment.mu.Unlock()
			return receipt, err
		}
		row, err := LoadStableLink(validationCtx, conn, a.taskID)
		_ = conn.Close()
		attachment.live.writeMu.Unlock()
		attachment.mu.Unlock()
		if err != nil {
			return receipt, err
		}
		if row == nil || *row != attachment.row {
			return receipt, errors.New("stable runtime attachment owner changed")
		}
	}
	var certified *StableLink
	var certifiedEpoch uint64
	// An ambiguous or deferred cancellation still records the user's Stop,
	// but does not certify the route for later automatic recovery.
	if deferred == nil && !untracked && cancelErr == nil {
		definitive := runtimeTurnID == ""
		if runtimeTurnID != "" {
			fields, err := strictFields(receipt.Disposition, "state")
			definitive = err == nil && oneOf(jsonString(fields["state"]), "providerAccepted", "rejected", "terminal")
		}
		if owner, ok := a.owner.(interface {
			Grant() runtimeipc.ControlGrant
		}); definitive && ok && owner.Grant().Epoch != 0 {
			a.attachment.mu.Lock()
			if !a.attachment.stopped {
				row := a.attachment.row
				certified = &row
				certifiedEpoch = owner.Grant().Epoch
			}
			a.attachment.mu.Unlock()
		}
	}
	var stoppedHostHold bool
	var fallbackCancel bool
	stopErr := a.attachment.live.recordUserStop(context.WithoutCancel(ctx), a.taskID, now, labels, newID, certified, certifiedEpoch, func(ctx context.Context, conn *sql.Conn, snapshot map[string]json.RawMessage) error {
		if deferred != nil {
			candidate, err := candidateDeferredCancel(ctx, conn, a.attachment.row, snapshot, runtimeTurnID)
			if err != nil {
				return err
			}
			if candidate == nil || !sameStableSubmission(candidate.Submission, deferred.Submission) {
				return errors.New("deferred cancellation submission changed")
			}
			if err = validateDeferredCancelCommand(ctx, conn, candidate.Submission, commandID); err != nil {
				return err
			}
			fallbackCancel = true
			if err = insertDeferredStableCancel(ctx, conn, a.attachment.row, candidate.Submission, commandID); err != nil {
				return err
			}
		}
		if untracked {
			stillUntracked, err := isUntrackedStableTurn(ctx, conn, a.attachment.row, runtimeTurnID)
			if err != nil || !stillUntracked {
				return errors.New("untracked runtime turn changed")
			}
			if err = validateDeferredCancelCommand(ctx, conn, StableSubmission{}, commandID); err != nil {
				return err
			}
			fallbackCancel = true
			if err = insertUntrackedStableCancel(ctx, conn, a.attachment.row, runtimeTurnID, commandID); err != nil {
				return err
			}
		}
		if err := recordStableResourceStop(ctx, conn, a.attachment.row, runtimeTurnID); err != nil {
			return err
		}
		var err error
		stoppedHostHold, err = fenceStoppedHostHolds(ctx, conn, a.attachment.row, runtimeTurnID, snapshot)
		return err
	})
	if stopErr != nil && (deferred != nil || untracked) && fallbackCancel {
		// A failed task write must not prevent a best-effort cancellation.
		// The error remains visible because no durable Stop was committed.
		receipt, _, cancelErr = a.cancelTurnLocked(ctx, runtimeTurnID, commandID)
	}
	if stopErr == nil {
		a.localHold = false
		if deferred != nil || untracked {
			a.attachment.mu.Lock()
			if a.attachment.gate.cancelling == nil {
				a.attachment.gate.cancelling = make(map[string]struct{})
			}
			a.attachment.gate.cancelling[runtimeTurnID] = struct{}{}
			if a.attachment.gate.active == runtimeTurnID {
				a.attachment.gate.active = ""
			}
			a.attachment.mu.Unlock()
			receipt, cancelErr = a.advanceDeferredCancel(ctx)
		}
		stopErr = a.drainResourceLifecycleLocked(context.WithoutCancel(ctx))
	}
	if notify != nil {
		notify(stopErr)
	}
	if stopErr == nil && stoppedHostHold {
		return receipt, errors.Join(cancelErr, errors.New("stopped host-held submission requires reconciliation"))
	}
	return receipt, errors.Join(cancelErr, stopErr)
}
