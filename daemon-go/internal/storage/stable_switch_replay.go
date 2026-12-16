package storage

import (
	"context"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// ReplayStoppedProviderSwitch applies the final host pages after this owner
// confirmed termination but found intervening events. The lifecycle owner must
// hold its route gate and supply ordered event publication. On success the
// caller must retire that route and reject the stale handoff.
func (a *ManagedStableAttachment) ReplayStoppedProviderSwitch(ctx context.Context, nowSeconds, nowMillis uint64, newID func() (string, error), notify func([]StableDriverEvent)) error {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.manager == nil || a.attachment == nil || !a.switchStopConfirmed || newID == nil || notify == nil {
		return errors.New("stopped provider replay is unavailable")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return errors.New("stable runtime attachment was replaced")
	}
	if err := a.requireResourceCleanupLocked(context.WithoutCancel(ctx)); err != nil {
		return err
	}
	if err := a.drainResourceLifecycleLocked(context.WithoutCancel(ctx)); err != nil {
		return err
	}
	attachment := a.attachment
	attachment.mu.Lock()
	if !attachment.stopped {
		attachment.mu.Unlock()
		return errors.New("stable runtime is not stopped")
	}
	attachment.stopped = false
	attachment.mu.Unlock()
	// After a failed replay or lost ACK, do not retry without reconciliation.
	a.switchStopConfirmed = false
	for {
		result, err := attachment.poll(context.WithoutCancel(ctx), 0, nowSeconds, nowMillis, newID, notify, nil, nil)
		if result.Committed {
			err = errors.Join(err, a.drainResourceLifecycleLocked(context.WithoutCancel(ctx)))
		}
		if err != nil {
			return err
		}
		if result.AckErr != nil {
			return result.AckErr
		}
		if !result.Committed {
			attachment.mu.Lock()
			attachment.stopped = true
			attachment.mu.Unlock()
			// A verified terminated inventory can have its final event already checkpointed.
			if !a.switchRecoveryVerified || attachment.row.AppliedSeq == 0 {
				return errors.New("stopped runtime replay did not reach termination")
			}
			break
		}
		if result.Terminated {
			break
		}
	}
	attachment.mu.Lock()
	defer attachment.mu.Unlock()
	cursor := runtimeipc.EventCursor{SessionID: attachment.row.RuntimeSessionID, Generation: attachment.row.Generation, Applied: attachment.row.AppliedSeq}
	page, err := attachment.host.Events(context.WithoutCancel(ctx), attachment.epoch, cursor, 0)
	if err != nil {
		return err
	}
	if _, err = validateStablePage(attachment.row, page); err != nil {
		return err
	}
	if len(page.Events) != 0 || page.HighWater != cursor.Applied {
		return errors.New("stopped runtime has further events requiring reconciliation")
	}
	attachment.live.writeMu.Lock()
	defer attachment.live.writeMu.Unlock()
	conn, err := attachment.live.db.Conn(context.WithoutCancel(ctx))
	if err != nil {
		return err
	}
	defer conn.Close()
	row, err := LoadStableLink(context.WithoutCancel(ctx), conn, a.taskID)
	if err != nil {
		return err
	}
	if row == nil || *row != attachment.row {
		return ErrSessionWriteConflict
	}
	if a.stream != nil {
		if err = refreshSwitchSubmissionReceipts(context.WithoutCancel(ctx), conn, a.stream, *row); err != nil {
			return err
		}
	}
	if err = ensureSwitchCanRetireIntents(context.WithoutCancel(ctx), conn, a.taskID, row); err != nil {
		return err
	}
	if err = retireStableCheckpoint(context.WithoutCancel(ctx), conn, *row, a.switchStopCommand); err != nil {
		return err
	}
	return ErrSwitchReplayChanged
}
