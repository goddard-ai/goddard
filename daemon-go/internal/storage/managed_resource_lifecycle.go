package storage

import (
	"context"
	"errors"
)

// requireResourceCleanupLocked prevents retiring a watched generation after
// reattachment without restoring both cleanup functions.
func (a *ManagedStableAttachment) requireResourceCleanupLocked(ctx context.Context) error {
	if a.resourceCleanup != nil && a.resourceCandidateCleanup != nil {
		return nil
	}
	if a.attachment == nil || a.attachment.live == nil || a.attachment.live.db == nil {
		return errors.New("resource lifecycle is unavailable")
	}
	a.attachment.mu.Lock()
	row := a.attachment.row
	a.attachment.mu.Unlock()
	conn, err := a.attachment.live.db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	watched, err := hasStableResourceWatch(ctx, conn, row)
	if err != nil {
		return err
	}
	if watched {
		return errors.New("watched resource cleanup requires reconciliation")
	}
	return nil
}

// EnableResourceLifecycle attaches cleanup to an already watched generation.
// The caller must reconcile history before the watch and must serialize all
// resource operations with this attachment's ownership gate. This does not
// grant resource-command access or reconstruct an agent's in-memory owner.
// When candidates are recorded, cancelPrepared must perform idempotent
// exact-ID broker cancellation; cleanup fails closed if it is unavailable.
func (a *ManagedStableAttachment) EnableResourceLifecycle(ctx context.Context, cancelScope func(string, string) error, cancelPrepared ...func(string, string) error) error {
	if cancelScope == nil {
		return errors.New("resource cleanup is unavailable")
	}
	if len(cancelPrepared) > 1 {
		return errors.New("invalid prepared resource cleanup")
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.resourceRetired || a.manager == nil || a.attachment == nil {
		return errors.New("stable runtime attachment is closed")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return errors.New("stable runtime attachment was replaced")
	}
	if a.resourceCleanup != nil {
		return errors.New("resource lifecycle is already enabled")
	}
	a.resourceCleanup = cancelScope
	if len(cancelPrepared) == 1 {
		a.resourceCandidateCleanup = cancelPrepared[0]
	}
	if err := a.drainResourceLifecycleLocked(ctx); err != nil {
		a.resourceCleanup = nil
		a.resourceCandidateCleanup = nil
		return err
	}
	return nil
}

// drainResourceLifecycleLocked keeps the attachment gate through both broker
// cleanup and durable acknowledgement. A failure leaves its fence for retry.
func (a *ManagedStableAttachment) drainResourceLifecycleLocked(ctx context.Context) error {
	if a.resourceCleanup == nil {
		return nil
	}
	if a.attachment == nil || a.attachment.live == nil || a.attachment.live.db == nil {
		return errors.New("resource lifecycle is unavailable")
	}
	a.attachment.mu.Lock()
	row := a.attachment.row
	a.attachment.mu.Unlock()
	conn, err := a.attachment.live.db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	stored, err := LoadStableLink(ctx, conn, row.SessionID)
	if err != nil {
		return err
	}
	if stored == nil || *stored != row {
		return ErrSessionWriteConflict
	}
	var watched bool
	err = conn.QueryRowContext(ctx, `SELECT EXISTS(SELECT 1 FROM go_stable_resource_watches WHERE task_id=? AND runtime_instance=? AND runtime_session_id=? AND generation=?)`, row.SessionID, row.RuntimeInstance, row.RuntimeSessionID, row.Generation).Scan(&watched)
	if err != nil {
		return err
	}
	if !watched {
		return errors.New("resource lifecycle is not watched")
	}
	if _, err = ProcessStableResourceStop(ctx, conn, row, a.resourceCleanup, a.resourceCandidateCleanup); err != nil {
		return err
	}
	for {
		processed, err := ProcessNextStableResourceLifecycle(ctx, conn, row, a.resourceCleanup, a.resourceCandidateCleanup)
		if err != nil {
			return err
		}
		if !processed {
			break
		}
	}
	state, err := LoadStableResourceTurn(ctx, conn, row)
	if err != nil {
		return err
	}
	if state.StopCleanupPending || state.Pending.Sequence != 0 {
		return errors.New("resource lifecycle requires reconciliation")
	}
	a.resourceObservedTurn = ""
	if state.Phase == "open" {
		a.resourceObservedTurn = state.TurnID
	}
	return nil
}
