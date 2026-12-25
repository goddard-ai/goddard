package backend

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// agentRenameSelf consumes a single-use grant or waits for explicit approval.
func (b *FixtureMetadataBackend) agentRenameSelf(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	if agent == "" {
		return nil, errors.New("agent rename requires a scoped task credential")
	}
	task, err := wireuuid.Normalize(agent)
	if err != nil || task == nilTask {
		return nil, errors.New("agent rename requires a scoped task credential")
	}
	fields, err := exactObject(request.Command, "type", "title")
	if err != nil {
		return nil, err
	}
	var title *string
	if json.Unmarshal(fields["title"], &title) != nil || title == nil {
		return nil, errors.New("invalid task title")
	}
	trimmed := strings.TrimSpace(*title)
	if trimmed == "" {
		return nil, errors.New("a task title cannot be empty")
	}
	if b.Sessions == nil {
		return nil, errors.New("task state coordination unavailable")
	}
	if request.StableIngress && !request.DeferredIngress {
		return nil, errors.New("agent rename requires deferred ingress")
	}
	b.mu.Lock()
	snapshot, err := b.Sessions.Get(task)
	if err != nil {
		b.mu.Unlock()
		return nil, err
	}
	if snapshot == nil {
		b.mu.Unlock()
		return nil, fmt.Errorf("task %s is unknown to the daemon", task)
	}
	var managed, allowed bool
	_ = json.Unmarshal(snapshot["boss_managed"], &managed)
	if managed {
		b.mu.Unlock()
		return nil, errors.New("Boss identity names are controlled through Boss operations")
	}
	_ = json.Unmarshal(snapshot["agent_rename_allowed"], &allowed)
	recovery := runtimeipc.IngressRecoveryFromContext(ctx)
	if recovery != nil && (!request.StableIngress || !request.DeferredIngress || recovery.Request.RequestID != request.RequestID) {
		b.mu.Unlock()
		return nil, errors.New("invalid agent rename recovery")
	}
	interactive := !allowed || recovery != nil
	if interactive {
		var current string
		_ = json.Unmarshal(snapshot["title"], &current)
		b.mu.Unlock()
		if b.RenameApproval == nil {
			return nil, errors.New("fixture agent rename approval is not available")
		}
		alreadyApplied, err := b.RenameApproval(ctx, request, task, *title, current)
		if err != nil {
			return nil, err
		}
		if alreadyApplied {
			if recovery == nil {
				return nil, errors.New("invalid recovered rename result")
			}
			if err := ctx.Err(); err != nil {
				return nil, err
			}
			if b.Hub != nil {
				b.Hub.BroadcastTaskStateChanged(nil)
			}
			return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
		}
		b.mu.Lock()
		snapshot, err = b.Sessions.Get(task)
		if err != nil || snapshot == nil {
			b.mu.Unlock()
			if err != nil {
				return nil, err
			}
			return nil, fmt.Errorf("task %s is unknown to the daemon", task)
		}
	}
	defer b.mu.Unlock()
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	var loaded bool = true
	if raw, ok := snapshot["detail_loaded"]; ok {
		_ = json.Unmarshal(raw, &loaded)
	}
	var before map[string]json.RawMessage
	var columns storage.SessionColumns
	if loaded {
		before, columns, err = b.Sessions.BeginSessionUpdate(ctx, task)
	} else {
		before, columns, err = b.Sessions.BeginColdSessionUpdate(ctx, task)
	}
	if err != nil {
		return nil, err
	}
	// The grant and ownership must still hold on the exact snapshot being saved.
	allowed = false
	managed = false
	_ = json.Unmarshal(before["agent_rename_allowed"], &allowed)
	_ = json.Unmarshal(before["boss_managed"], &managed)
	if (!interactive && !allowed) || managed {
		return nil, errors.New("agent rename approval changed")
	}
	if columns.MetadataRevision >= math.MaxInt64 {
		return nil, errors.New("task metadata revision exhausted")
	}
	raw, _ := json.Marshal(map[string]any{"type": "rename", "title": trimmed})
	edit, err := storage.DecodeTaskMetadataEdit(raw)
	if err != nil {
		return nil, err
	}
	candidate, err := storage.ApplyTaskMetadataEdit(before, edit)
	if err != nil {
		return nil, err
	}
	candidate["metadata_revision"], _ = json.Marshal(columns.MetadataRevision + 1)
	if columns.Title != trimmed {
		now := uint64(time.Now().Unix())
		if b.Now != nil {
			now = b.Now()
		}
		candidate["updated_at"], _ = json.Marshal(now)
	}
	updated, err := storage.TaskMetadataColumns(columns, candidate)
	if err != nil {
		return nil, err
	}
	change := storage.LiveSessionChange{Expected: before, Candidate: candidate, Columns: updated}
	if request.StableIngress {
		authority, ok := runtimeipc.IngressAuthorityFromContext(ctx)
		if !ok {
			return nil, errors.New("agent rename owner evidence is unavailable")
		}
		err = b.Sessions.ApplyDeferredAgentRename(ctx, change, request.RequestID, request.Command, authority.Epoch, interactive)
	} else {
		err = b.Sessions.ApplyTaskMetadataChanges(ctx, []storage.LiveSessionChange{change}, nil)
	}
	if err != nil {
		return nil, err
	}
	// Stable ingress bypasses the WebSocket dispatcher, which normally broadcasts.
	if request.StableIngress && b.Hub != nil {
		b.Hub.BroadcastTaskStateChanged(nil)
	}
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}
