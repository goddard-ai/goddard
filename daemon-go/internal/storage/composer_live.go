package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// EnqueueComposerPrompt commits the human submission receipt and the
// sender-less daemon queue entry together under the current runtime fence.
// The caller holds the employee lifecycle, route and Boss authority lease.
func (a *ManagedStableAttachment) EnqueueComposerPrompt(ctx context.Context, id, content string, now uint64, receipt func(context.Context, *sql.Conn) error) ([]json.RawMessage, error) {
	id, err := wireuuid.Normalize(id)
	if err != nil || strings.TrimSpace(content) == "" || receipt == nil {
		return nil, errors.New("invalid employee submission")
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.closed || a.manager == nil || a.attachment == nil || a.attachment.live == nil || a.owner == nil {
		return nil, errors.New("employee runtime is unavailable")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		return nil, errors.New("employee runtime was replaced")
	}
	attachment := a.attachment
	attachment.mu.Lock()
	row := attachment.row
	stopped := attachment.stopped || attachment.gate.terminated
	attachment.mu.Unlock()
	if stopped {
		return nil, errors.New("employee runtime stopped")
	}
	live := attachment.live
	snapshot, columns, err := live.BeginSessionUpdate(ctx, a.taskID)
	if err != nil {
		return nil, err
	}
	if !sessionDetailLoaded(snapshot) || columns.ArchivedAt != nil || !columns.BossManaged || metadataBool(snapshot, "incognito") || metadataBool(snapshot, "quarantined") {
		return nil, errors.New("employee prompt target is unavailable")
	}
	candidate, agent, err := appendAgentMessage(snapshot, id, nil, content, now)
	if err != nil {
		return nil, err
	}
	columns.UpdatedAt = now
	owner, ok := a.owner.(interface {
		Grant() runtimeipc.ControlGrant
	})
	if !ok {
		return nil, errors.New("employee controller is unavailable")
	}
	change := LiveSessionChange{Expected: snapshot, Candidate: candidate, Columns: columns, certifyRoute: &row, certifyEpoch: owner.Grant().Epoch}
	if err := live.applySessionChanges(ctx, []LiveSessionChange{change}, nil, receipt); err != nil {
		return nil, err
	}
	return agent, nil
}
