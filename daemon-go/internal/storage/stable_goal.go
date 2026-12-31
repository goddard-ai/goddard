package storage

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

var (
	ErrGoalRejected  = errors.New("runtime rejected the thread goal operation")
	ErrGoalUncertain = errors.New("thread goal outcome is uncertain; refresh before making another change")
)

// A replace may already have cleared the old goal when the reply is lost.
// Bind both RPCs to one deduplicated host command and never resend it.
func (a *ManagedStableAttachment) ApplyThreadGoal(ctx context.Context, id string, operation json.RawMessage) error {
	a.mu.Lock()
	defer a.mu.Unlock()
	owner, ok := a.owner.(*runtimeipc.SharedController)
	if !ok || a.closed || a.manager == nil || a.attachment == nil || a.stream == nil || !a.stream.SupportsCapability("codex-goal-v1") {
		return errors.New("native thread goals are unavailable")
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
	if attachment.stopped || attachment.gate.terminated || a.switchStopConfirmed {
		return errors.New("stable runtime attachment is stopped")
	}
	live := attachment.live
	live.writeMu.Lock()
	defer live.writeMu.Unlock()
	live.mu.Lock()
	track := live.updates[a.taskID]
	eligible := track != nil && track.columns.Provider == "codex" && track.columns.ArchivedAt == nil && !track.columns.BossManaged && !track.reserved && !track.dirty && !track.cold
	live.mu.Unlock()
	if !eligible {
		return errors.New("native goals require an active unmanaged Codex session")
	}
	if err := live.CheckComputerControl(ctx, a.taskID); err != nil {
		return err
	}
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
	action, err := json.Marshal(map[string]any{"op": "goal", "operation": operation})
	if err != nil {
		return err
	}
	ref := &runtimeipc.SessionRef{SessionID: stored.RuntimeSessionID, Generation: stored.Generation}
	receipt, err := owner.ExecuteOnce(ctx, id, ref, action)
	if err == nil && receipt.CommandID == id {
		fields, e := strictFields(receipt.Disposition, "state", "outcome")
		if e == nil && jsonString(fields["state"]) == "terminal" {
			result, e := strictFields(fields["outcome"], "kind")
			if e == nil && jsonString(result["kind"]) == "completed" {
				return nil
			}
		}
		if e == nil && jsonString(fields["state"]) == "rejected" {
			return ErrGoalRejected
		}
	}
	return ErrGoalUncertain
}
