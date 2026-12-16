package storage

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// TakeRestoredRequests returns already-applied openings exactly once for this
// attachment. They must be published before replay starts.
func (a *ManagedStableAttachment) TakeRestoredRequests(ctx context.Context, newID func() (string, error)) ([]StableRequestEvent, error) {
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
	suppressed, err := a.resolveReadonlyApprovals(ctx, openings, newID)
	if err != nil {
		a.attachment.stopped = true
		return nil, err
	}
	filtered := make([]StableRequestEvent, 0, len(events))
	for i, event := range events {
		var envelope struct {
			Event struct {
				RequestID string `json:"requestId"`
			} `json:"event"`
		}
		if json.Unmarshal(openings[i], &envelope) != nil {
			a.attachment.stopped = true
			return nil, errors.New("invalid restored runtime request")
		}
		if !suppressed[envelope.Event.RequestID] {
			filtered = append(filtered, event)
		}
	}
	a.attachment.restored = nil
	a.attachment.restoredOpenings = nil
	return filtered, nil
}

// ResolvePendingRequest confirms the host's original pending request before
// sending one answer. Any ambiguous execution stops this attachment until the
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
	if err = reconcileStableInventory(inventory, attachment.epoch, attachment.row, provider, nil, nil, true, &details); err != nil {
		return err
	}
	pending, err := ReconcileStablePendingRequests(ctx, a.stream, attachment.epoch, attachment.row, details.HighWater, details.OpenTurns, details.RequestIDs)
	if err != nil {
		return err
	}
	opening, ok := pending.Openings[requestID]
	if !ok {
		return errors.New("runtime request is no longer pending")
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
	var disposition struct {
		State   string `json:"state"`
		Outcome struct {
			Kind string `json:"kind"`
		} `json:"outcome"`
	}
	if json.Unmarshal(receipt.Disposition, &disposition) != nil || (disposition.State != "providerAccepted" && !(disposition.State == "terminal" && disposition.Outcome.Kind == "completed")) {
		attachment.stopped = true
		return errors.New("runtime answer outcome requires reconciliation")
	}
	return nil
}
