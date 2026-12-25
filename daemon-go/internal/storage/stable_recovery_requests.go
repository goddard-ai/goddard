package storage

import (
	"context"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

// recoveryPendingReader reuses the normal opening validation against one
// atomic host observation, without making further host calls.
type recoveryPendingReader map[string]*runtimeipc.PendingRequestSnapshot

func (r recoveryPendingReader) PendingRequest(_ context.Context, _ uint64, _ runtimeipc.SessionRef, id string) (*runtimeipc.PendingRequestSnapshot, error) {
	return r[id], nil
}

// RecoveryProviderRequests returns actionable provider controls at the
// attachment's committed host cursor. The caller must hold its task route
// gate until the returned controls are published in stream order. It does
// not include daemon-owned controls or background work.
func (a *ManagedStableAttachment) RecoveryProviderRequests(ctx context.Context) ([]StableRequestEvent, error) {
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
	if attachment.stopped || attachment.needsAck || len(attachment.state.UnsettledAnswers) != 0 {
		return nil, errors.New("runtime request recovery requires reconciliation")
	}
	live := attachment.live
	if live == nil || live.db == nil {
		return nil, errors.New("stable runtime task is unavailable")
	}
	live.writeMu.Lock()
	defer live.writeMu.Unlock()
	conn, err := live.db.Conn(ctx)
	if err != nil {
		return nil, err
	}
	stored, err := LoadStableLink(ctx, conn, a.taskID)
	_ = conn.Close()
	if err != nil {
		return nil, err
	}
	if stored == nil || *stored != attachment.row {
		return nil, errors.New("stable runtime attachment owner changed")
	}
	live.mu.Lock()
	track := live.updates[a.taskID]
	provider := ""
	if track != nil && !track.reserved && !track.cold && !track.missingDetail && !track.ephemeral && track.baseline != nil && sessionDetailLoaded(live.sessions[a.taskID]) {
		provider = track.columns.Provider
	}
	live.mu.Unlock()
	if provider == "" {
		return nil, errors.New("stable runtime task is unavailable")
	}
	ref := runtimeipc.SessionRef{SessionID: attachment.row.RuntimeSessionID, Generation: attachment.row.Generation}
	snapshot, err := a.stream.PendingRequestSet(ctx, attachment.epoch, ref)
	if err != nil {
		return nil, err
	}
	if snapshot.RuntimeInstance != attachment.row.RuntimeInstance || snapshot.Session != ref || snapshot.Status != "live" || snapshot.HighWater != attachment.row.AppliedSeq {
		return nil, errors.New("runtime request snapshot is not at the committed cursor")
	}
	requests := make(recoveryPendingReader, len(snapshot.Requests))
	ids := make([]string, 0, len(snapshot.Requests))
	for i := range snapshot.Requests {
		request := &snapshot.Requests[i]
		if _, exists := requests[request.RequestID]; exists {
			return nil, errors.New("duplicate pending runtime request")
		}
		requests[request.RequestID] = request
		ids = append(ids, request.RequestID)
	}
	pending, err := ReconcileStablePendingRequests(ctx, requests, attachment.epoch, attachment.row, snapshot.HighWater, snapshot.OpenTurns, ids)
	if err != nil {
		return nil, err
	}
	if len(pending.Unsettled) != 0 {
		return nil, errors.New("runtime request answers are unsettled")
	}
	events := make([]StableRequestEvent, 0, len(pending.Restore))
	seen := make(map[string]bool, 2)
	for _, opening := range pending.Restore {
		ignored, err := a.ignoredManagedRequest(opening)
		if err != nil {
			return nil, err
		}
		if ignored {
			continue
		}
		event, err := ProjectStableRequest(provider, opening)
		if err != nil {
			return nil, err
		}
		if (event.Kind != "permission" && event.Kind != "userInputRequested") || seen[event.Kind] {
			return nil, errors.New("runtime requests cannot be represented as recovery controls")
		}
		seen[event.Kind] = true
		events = append(events, event)
	}
	return events, nil
}
