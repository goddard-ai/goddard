package storage

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// noteUnsettledAnswers is called under the attachment gate. Reconciliation
// evidence is conservative: a later host event must clear each fence.
func (s *StableProjectionState) noteUnsettledAnswers(pending StablePendingRequests) {
	for id := range pending.Unsettled {
		s.noteUnsettledAnswer(id, pending.Through)
	}
}
func (s *StableProjectionState) noteUnsettledAnswer(id string, through uint64) {
	if s.UnsettledAnswers == nil {
		s.UnsettledAnswers = make(map[string]uint64)
	}
	if old, ok := s.UnsettledAnswers[id]; !ok || through > old {
		s.UnsettledAnswers[id] = through
	}
}

// RecoveryControlsReady rejects a recovery completion while a host answer may
// still be in flight. It does not claim other cached controls are authoritative.
func (a *ManagedStableAttachment) RecoveryControlsReady() bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.manager == nil || a.attachment == nil {
		return false
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return false
	}
	a.attachment.mu.Lock()
	defer a.attachment.mu.Unlock()
	return !a.attachment.stopped && len(a.attachment.state.UnsettledAnswers) == 0
}

// TakeRestoredRequests returns already-applied openings exactly once for this
// attachment. They must be published before replay starts.
func (a *ManagedStableAttachment) TakeRestoredRequests(ctx context.Context, nowSeconds, nowMillis uint64, newID func() (string, error)) ([]StableRequestEvent, error) {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed {
		return nil, errors.New("stable runtime attachment is closed")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return nil, errors.New("stable runtime attachment was replaced")
	}
	a.attachment.mu.Lock()
	defer a.attachment.mu.Unlock()
	if a.attachment.stopped {
		return nil, errors.New("stable runtime attachment is stopped")
	}
	events := a.attachment.restored
	openings := a.attachment.restoredOpenings
	if len(events) != len(openings) {
		return nil, errors.New("restored runtime requests are inconsistent")
	}
	suppressed, err := a.resolveAutomaticApprovals(ctx, openings, newID)
	if err != nil {
		a.attachment.stopped = true
		return nil, err
	}
	filtered := make([]StableRequestEvent, 0, len(events))
	var projectedOpenings []json.RawMessage
	for i, event := range events {
		ignored, err := a.ignoredManagedRequest(openings[i])
		if err != nil {
			a.attachment.stopped = true
			return nil, err
		}
		if ignored {
			continue
		}
		var envelope struct {
			Event struct {
				RequestID string `json:"requestId"`
			} `json:"event"`
		}
		if json.Unmarshal(openings[i], &envelope) != nil {
			a.attachment.stopped = true
			return nil, errors.New("invalid restored runtime request")
		}
		if warning, ok := suppressed[envelope.Event.RequestID]; ok {
			if warning != nil {
				body, _ := json.Marshal(warning.Error())
				filtered = append(filtered, StableRequestEvent{Kind: "error", Payload: body})
			}
		} else {
			filtered = append(filtered, event)
			projectedOpenings = append(projectedOpenings, openings[i])
		}
	}
	if len(projectedOpenings) != 0 {
		if err := a.persistRestoredRequests(ctx, projectedOpenings, nowSeconds, nowMillis, newID); err != nil {
			a.attachment.stopped = true
			return nil, err
		}
	}
	a.attachment.restored = nil
	a.attachment.restoredOpenings = nil
	return filtered, nil
}

// persistRestoredRequests applies restored driver events without moving the
// already committed host cursor. Ownership is checked in the same transaction
// as the task write, and no restored event is returned before commit.
func (a *ManagedStableAttachment) persistRestoredRequests(ctx context.Context, openings []json.RawMessage, nowSeconds, nowMillis uint64, newID func() (string, error)) error {
	live := a.attachment.live
	live.writeMu.Lock()
	defer live.writeMu.Unlock()
	live.mu.Lock()
	track := live.updates[a.taskID]
	if track == nil || track.reserved || track.cold || track.missingDetail || track.ephemeral || track.baseline == nil || !sessionDetailLoaded(live.sessions[a.taskID]) {
		live.mu.Unlock()
		return ErrSessionWriteConflict
	}
	track.reserved = true
	snapshot, columns, baseline := cloneSession(live.sessions[a.taskID]), cloneColumns(track.columns), *track.baseline
	live.mu.Unlock()
	defer func() { live.mu.Lock(); track.reserved = false; live.mu.Unlock() }()
	projectedColumns, projected, err := projectStablePage(columns, snapshot, openings, nowSeconds, nowMillis, newID, nil, nil, nil)
	if err != nil {
		return err
	}
	write, err := PrepareExistingSessionWrite(projectedColumns, projected, &baseline)
	if err != nil {
		return err
	}
	conn, err := live.db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, "BEGIN IMMEDIATE"); err != nil {
		return err
	}
	defer conn.ExecContext(context.Background(), "ROLLBACK")
	stored, err := LoadStableLink(ctx, conn, a.taskID)
	if err != nil {
		return err
	}
	if stored == nil || *stored != a.attachment.row {
		return errors.New("stable runtime attachment owner changed")
	}
	if err = write.Write(ctx, conn); err != nil {
		return err
	}
	next, err := sessionBaselineInTransaction(ctx, conn, a.taskID)
	if err != nil {
		return err
	}
	if _, err = conn.ExecContext(ctx, "COMMIT"); err != nil {
		return err
	}
	live.mu.Lock()
	live.sessions[a.taskID] = write.Session()
	track.columns, track.baseline = projectedColumns, next
	track.version++
	track.dirty = false
	live.mu.Unlock()
	return nil
}

// A recorded host disposition can leave the answer unresolved while the
// session continues to produce events. Never resend these answers.
var (
	ErrAnswerUncertain = errors.New("runtime answer acceptance is uncertain")
	ErrAnswerRejected  = errors.New("runtime answer was rejected")
)

// SupportsMuseInputActions checks the actual live host on reattachment.
func (a *ManagedStableAttachment) SupportsMuseInputActions() bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	return !a.closed && a.stream != nil && a.stream.SupportsCapability("muse-input-actions-v1")
}

// ResolvePendingRequest confirms the host's original pending request before
// sending one answer. A missing or invalid receipt stops this attachment until the
// next reconciliation, so a lost reply cannot silently trigger a resend.
func (a *ManagedStableAttachment) ResolvePendingRequest(ctx context.Context, requestID, commandID, kind, option string, answers []StableInputAnswer) error {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.manager == nil || a.attachment == nil || a.stream == nil || a.owner == nil {
		return errors.New("stable runtime attachment is closed")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return errors.New("stable runtime attachment was replaced")
	}
	attachment := a.attachment
	attachment.mu.Lock()
	defer attachment.mu.Unlock()
	if attachment.stopped {
		return errors.New("stable runtime attachment is stopped")
	}
	live := attachment.live
	live.writeMu.Lock()
	defer live.writeMu.Unlock()
	conn, err := live.db.Conn(ctx)
	if err != nil {
		return err
	}
	stored, err := LoadStableLink(ctx, conn, a.taskID)
	_ = conn.Close()
	if err != nil {
		return err
	}
	if stored == nil || *stored != attachment.row {
		return errors.New("stable runtime attachment owner changed")
	}
	live.mu.Lock()
	track := live.updates[a.taskID]
	provider := ""
	if track != nil {
		provider = track.columns.Provider
	}
	live.mu.Unlock()
	if provider == "" {
		return errors.New("stable runtime task is unavailable")
	}
	inventory, err := a.stream.Reconcile(ctx, attachment.epoch)
	if err != nil {
		return err
	}
	var details stableInventoryRequests
	if err = reconcileStableInventory(inventory, attachment.epoch, attachment.row, provider, nil, nil, true, &details, attachment.agentEvidence); err != nil {
		return err
	}
	pending, err := ReconcileStablePendingRequests(ctx, a.stream, attachment.epoch, attachment.row, details.HighWater, details.OpenTurns, details.RequestIDs)
	if err != nil {
		return err
	}
	attachment.state.noteUnsettledAnswers(pending)
	opening, ok := pending.Openings[requestID]
	if !ok {
		return errors.New("runtime request is no longer pending")
	}
	ignored, err := a.ignoredManagedRequest(opening)
	if err != nil {
		return err
	}
	if ignored {
		return errors.New("runtime request belongs to a cancelled predecessor turn")
	}
	presentation, err := ProjectStableRequest(provider, opening)
	if err != nil {
		return err
	}
	var resolution json.RawMessage
	switch kind {
	case "respond":
		if presentation.Kind != "permission" {
			return errors.New("runtime request is not an approval")
		}
		resolution, err = StableApprovalResolution(provider, option)
	case "respondUserInput":
		if presentation.Kind != "userInputRequested" {
			return errors.New("runtime request is not user input")
		}
		resolution, err = StableInputResolution(provider, presentation.InputSchema, answers)
	case "clarifyUserInput":
		if provider != "muse" || presentation.Kind != "userInputRequested" || !a.stream.SupportsCapability("muse-input-actions-v1") {
			return errors.New("runtime request does not support clarification")
		}
		content := []rune(option)
		resolution, err = json.Marshal(map[string]string{"action": "clarify", "content": string(content[:min(len(content), 500)])})
	case "cancelUserInput":
		if presentation.Kind != "userInputRequested" {
			return errors.New("runtime request is not user input")
		}
		resolution, err = StableCancelInputResolution(provider)
	default:
		return errors.New("unsupported runtime request response")
	}
	if err != nil {
		return err
	}
	action, err := json.Marshal(map[string]any{"op": "resolveRequest", "requestId": requestID, "resolution": resolution})
	if err != nil {
		return err
	}
	ref := &runtimeipc.SessionRef{SessionID: attachment.row.RuntimeSessionID, Generation: attachment.row.Generation}
	receipt, err := a.owner.Execute(ctx, commandID, ref, action)
	if err != nil {
		attachment.stopped = true
		return errors.New("runtime answer outcome requires reconciliation")
	}
	warning, valid := answerDisposition(receipt.Disposition)
	if !valid {
		attachment.stopped = true
		return errors.New("runtime answer outcome requires reconciliation")
	}
	attachment.state.noteUnsettledAnswer(requestID, details.HighWater)
	return warning
}

// answerDisposition separates an explicit host warning from an unusable
// receipt. Only the latter requires detaching to reconcile the command.
func answerDisposition(raw json.RawMessage) (warning error, valid bool) {
	fields, err := strictFields(raw, "state", "outcome", "stage", "code", "detail")
	if err != nil {
		return nil, false
	}
	switch jsonString(fields["state"]) {
	case "uncertain":
		return ErrAnswerUncertain, validRuntimeWarning(fields)
	case "rejected":
		return ErrAnswerRejected, validRuntimeWarning(fields)
	case "providerAccepted":
		return nil, true
	case "terminal":
		outcome, err := strictFields(fields["outcome"], "kind")
		return nil, err == nil && jsonString(outcome["kind"]) == "completed"
	default:
		return nil, false
	}
}

func validRuntimeWarning(fields map[string]json.RawMessage) bool {
	var detail *string
	switch jsonString(fields["state"]) {
	case "rejected":
		return oneOf(jsonString(fields["code"]), "unknownSession", "generationMismatch", "fenced", "held", "providerRefused", "spawnFailed", "invalidAction", "requiresReplacement", "alreadyResolved", "unknownRequest", "interrupted", "capacity", "stale") && json.Unmarshal(fields["detail"], &detail) == nil && detail != nil
	case "uncertain":
		return oneOf(jsonString(fields["stage"]), "dispatchUnknown", "acceptanceUnknown", "outcomeUnknown", "answerDeliveryUnknown") && json.Unmarshal(fields["detail"], &detail) == nil && detail != nil

	default:
		return false
	}
}
