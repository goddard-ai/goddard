package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ClientPrompt is a user-authorized RPC. It never carries or acknowledges
// a runtime host ingress grant.
type ClientPrompt struct {
	Target                string
	selector              agentSelector
	id, content, delivery string
	sender                *string
}

func (s *LiveSessions) ResolveClientPrompt(ctx context.Context, raw json.RawMessage, id, sender string) (ClientPrompt, error) {
	var p ClientPrompt
	if _, scoped := runtimeipc.IngressAuthorityFromContext(ctx); scoped {
		return p, ErrAgentPromptDenied
	}
	fields, err := strictFields(raw, "type", "taskId", "threadId", "provider", "prompt", "delivery")
	sel, ok := promptSelector(fields)
	delivery, valid := agentPromptDelivery(fields)
	content := jsonString(fields["prompt"])
	if err != nil || jsonString(fields["type"]) != "agentPrompt" || !ok || !valid || strings.TrimSpace(content) == "" {
		return p, errors.New("invalid agent prompt")
	}
	if p.id, err = wireuuid.Normalize(id); err != nil {
		return p, err
	}
	p.Target = sel.task
	p.selector, p.content, p.delivery = sel, content, delivery
	if sender != "" {
		p.sender = &sender
	}
	if sel.thread != "" {
		p.Target, err = s.ResolveAgentThread(ctx, sel.thread, sel.provider)
		if err != nil {
			return p, err
		}
	}
	if !s.HasSession(p.Target) {
		return p, errors.New("agent prompt target is unknown to the daemon")
	}
	return p, nil
}

// EnqueueClientPrompt rechecks the cursor against the version used for the
// write. A detached target must still have no runtime link at commit.
func (s *LiveSessions) EnqueueClientPrompt(ctx context.Context, p ClientPrompt, a *ManagedStableAttachment, now uint64, authorize func(context.Context, *sql.Conn) error) ([]json.RawMessage, error) {
	if authorize == nil || p.id == "" || p.Target == "" {
		return nil, ErrAgentPromptDenied
	}
	if p.delivery == "steer" && a == nil {
		return nil, fmt.Errorf("task %s has no running session to steer", p.Target)
	}
	if a != nil {
		if a.taskID != p.Target {
			return nil, ErrAgentPromptDenied
		}
		return a.enqueueAttachedPrompt(ctx, p.id, p.content, EmployeeInput{}, now, authorize, &p, nil)
	}
	snapshot, columns, err := s.BeginSessionUpdate(ctx, p.Target)
	if err != nil {
		return nil, err
	}
	if !sessionDetailLoaded(snapshot) || columns.BossManaged || columns.ArchivedAt != nil || columns.Status != "idle" || columns.FriendPeerID != nil || metadataBool(snapshot, "incognito") || metadataBool(snapshot, "quarantined") || !p.matches(snapshot) {
		return nil, ErrAgentPromptDenied
	}
	candidate, queue, err := appendAgentMessage(snapshot, p.id, p.sender, p.content, now)
	if err != nil {
		return nil, err
	}
	columns.UpdatedAt = now
	change := LiveSessionChange{Expected: snapshot, Candidate: candidate, Columns: columns, agentQueueOnly: true}
	err = s.applySessionChanges(ctx, []LiveSessionChange{change}, nil, func(ctx context.Context, conn *sql.Conn) error {
		link, err := LoadStableLink(ctx, conn, p.Target)
		if err != nil {
			return err
		}
		if link != nil {
			return ErrAgentPromptScheduleUnavailable
		}
		return authorize(ctx, conn)
	})
	return queue, err
}

func (p ClientPrompt) matches(row sessionFields) bool {
	if p.selector.thread != "" {
		return p.selector.matchesCursor(row["provider_cursor"])
	}
	return p.Target == p.selector.task
}

func (s *LiveSessions) CheckPromptSender(ctx context.Context, sender string, authorize func(context.Context, *sql.Conn, string) error) error {
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, "BEGIN"); err != nil {
		return err
	}
	defer conn.ExecContext(context.WithoutCancel(ctx), "ROLLBACK")
	return authorize(ctx, conn, sender)
}
