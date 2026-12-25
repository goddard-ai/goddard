package storage

import (
	"context"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// ErrWorkingTurnEventsPending means the host has a working turn whose journal
// has advanced beyond the committed task cursor. Its events must be applied
// and acknowledged before the turn can be used as evidence.
var ErrWorkingTurnEventsPending = errors.New("working turn has unapplied runtime events")

// RecoveryWorkingTurn proves a single working host turn at the committed and
// acknowledged task cursor. The caller must retain its task route gate until
// the result is applied. Older hosts cannot provide this evidence.
func (a *ManagedStableAttachment) RecoveryWorkingTurn(ctx context.Context) (bool, error) {
	turn, err := a.RecoveryWorkingTurnID(ctx)
	return turn != "", err
}

// RecoveryWorkingTurnID returns the verified host turn identity, or an empty
// string when no single working turn is available. The route gate must remain
// held until the evidence is consumed.
func (a *ManagedStableAttachment) RecoveryWorkingTurnID(ctx context.Context) (string, error) {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.manager == nil || a.attachment == nil || a.stream == nil {
		return "", errors.New("stable runtime attachment is closed")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return "", errors.New("stable runtime attachment was replaced")
	}
	attachment := a.attachment
	attachment.mu.Lock()
	defer attachment.mu.Unlock()
	if attachment.stopped || attachment.needsAck || attachment.gate.terminated || attachment.gate.releasePending || len(attachment.gate.cancelling) != 0 {
		return "", errors.New("runtime turn recovery requires reconciliation")
	}
	live := attachment.live
	if live == nil || live.db == nil {
		return "", errors.New("stable runtime task is unavailable")
	}
	live.writeMu.Lock()
	defer live.writeMu.Unlock()
	conn, err := live.db.Conn(ctx)
	if err != nil {
		return "", err
	}
	stored, err := LoadStableLink(ctx, conn, a.taskID)
	_ = conn.Close()
	if err != nil {
		return "", err
	}
	if stored == nil || *stored != attachment.row {
		return "", errors.New("stable runtime attachment owner changed")
	}
	live.mu.Lock()
	track := live.updates[a.taskID]
	available := track != nil && !track.reserved && !track.cold && !track.missingDetail && !track.ephemeral && track.baseline != nil && sessionDetailLoaded(live.sessions[a.taskID])
	live.mu.Unlock()
	if !available {
		return "", errors.New("stable runtime task is unavailable")
	}
	ref := runtimeipc.SessionRef{SessionID: attachment.row.RuntimeSessionID, Generation: attachment.row.Generation}
	snapshot, err := a.stream.PendingRequestSet(ctx, attachment.epoch, ref)
	if err != nil {
		return "", err
	}
	if snapshot.RuntimeInstance != attachment.row.RuntimeInstance || snapshot.Session != ref || snapshot.Status != "live" || snapshot.HighWater < attachment.row.AppliedSeq {
		return "", errors.New("runtime turn snapshot is not at the committed cursor")
	}
	if snapshot.WorkingTurns == nil {
		return "", errors.New("runtime working-turn evidence is unavailable")
	}
	if len(snapshot.OpenTurns) != 1 || len(snapshot.WorkingTurns) != 1 {
		return "", nil
	}
	if snapshot.WorkingTurns[0] != snapshot.OpenTurns[0] {
		return "", nil
	}
	if snapshot.HighWater > attachment.row.AppliedSeq {
		return "", ErrWorkingTurnEventsPending
	}
	if snapshot.WorkingTurns[0] != attachment.gate.active {
		return "", nil
	}
	return snapshot.WorkingTurns[0], nil
}
