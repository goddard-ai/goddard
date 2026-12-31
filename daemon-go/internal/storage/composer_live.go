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

// EmployeeInput binds the queue sender and an optional daemon interruption.
// A supervisor can queue a prompt. Only coordinator input interrupts the
// current turn on stable providers without steering support.
type EmployeeInput struct {
	Sender      *string
	InterruptID string
}

// EnqueueComposerPrompt commits the employee submission receipt and the
// attributed daemon queue entry together under the current runtime fence.
// The caller holds the employee lifecycle, route and Boss authority lease.
func (a *ManagedStableAttachment) EnqueueComposerPrompt(ctx context.Context, id, content string, input EmployeeInput, now uint64, receipt func(context.Context, *sql.Conn) error) ([]json.RawMessage, error) {
	return a.enqueueAttachedPrompt(ctx, id, content, input, now, receipt, nil, nil)
}

func (a *ManagedStableAttachment) enqueueAttachedPrompt(ctx context.Context, id, content string, input EmployeeInput, now uint64, receipt func(context.Context, *sql.Conn) error, client *ClientPrompt, report *BossReport) ([]json.RawMessage, error) {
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
	turn := attachment.gate.active
	active := turn != ""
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
	if !sessionDetailLoaded(snapshot) || columns.ArchivedAt != nil || columns.BossManaged != (client == nil) || metadataBool(snapshot, "incognito") || metadataBool(snapshot, "quarantined") {
		return nil, errors.New("employee prompt target is unavailable")
	}
	sender := input.Sender
	if client != nil {
		if columns.FriendPeerID != nil || !client.matches(snapshot) {
			return nil, ErrAgentPromptDenied
		}
		// The stable driver reports supports_steer=false. Interrupt falls
		// back to the queue even while the provider is executing a turn.
		if client.delivery == "steer" {
			if !active {
				return nil, fmt.Errorf("task %s has no running turn to steer", a.taskID)
			}
			return nil, errors.New("the task's provider does not support steering")
		}
		sender = client.sender
	}
	var trigger json.RawMessage
	if report != nil {
		sender = &report.Sender
		trigger = report.Trigger
	}
	candidate, agent, err := appendQueuedAgentMessage(snapshot, id, sender, content, now, trigger)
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
	change := LiveSessionChange{Expected: snapshot, Candidate: candidate, Columns: columns, certifyRoute: &row, certifyEpoch: owner.Grant().Epoch, bossQueueReceipt: client == nil}
	if err := live.applySessionChanges(ctx, []LiveSessionChange{change}, nil, receipt); err != nil {
		return nil, err
	}
	if active && input.InterruptID != "" {
		// Only issue cancellation after the queue and its receipt are durable.
		// Keep the attachment lock so a replacement turn can never be targeted.
		if _, _, err := a.cancelTurnLocked(ctx, turn, input.InterruptID); err != nil {
			return agent, fmt.Errorf("employee input committed but interruption requires reconciliation: %w", err)
		}
	}
	return agent, nil
}

// BossReport is created by daemon-owned employee lifecycle operations.
type BossReport struct {
	Target, Sender, ID, Content string
	Trigger                     json.RawMessage
}

// EnqueueBossReport commits the report marker and the sender's roster change
// together. A dormant target must not have an unclaimed runtime link.
func (s *LiveSessions) EnqueueBossReport(ctx context.Context, a *ManagedStableAttachment, report BossReport, now uint64, commit func(context.Context, *sql.Conn) error) ([]json.RawMessage, error) {
	if commit == nil || len(report.Trigger) == 0 || strings.TrimSpace(report.Content) == "" {
		return nil, errors.New("invalid Boss report")
	}
	if a != nil {
		if a.taskID != report.Target {
			return nil, errors.New("Boss report target changed")
		}
		return a.enqueueAttachedPrompt(ctx, report.ID, report.Content, EmployeeInput{}, now, commit, nil, &report)
	}
	return s.enqueueDormantBossMessage(ctx, report, now, commit)
}

// EnqueueCounselInstruction uses the recommendation ID for both the queue
// entry and subsequent transcript message. The stable adapter must interrupt
// an active Boss turn only after the durable mirror has committed.
func (s *LiveSessions) EnqueueCounselInstruction(ctx context.Context, a *ManagedStableAttachment, msg BossReport, now uint64, commit func(context.Context, *sql.Conn) error) ([]json.RawMessage, error) {
	if commit == nil || msg.Target == msg.Sender || msg.Sender == "" || msg.ID == "" || msg.Content == "" || len(msg.Trigger) > 0 {
		return nil, errors.New("invalid Counsel instruction")
	}
	if a == nil {
		return s.enqueueDormantBossMessage(ctx, msg, now, commit)
	}
	if a.taskID != msg.Target {
		return nil, ErrAgentPromptScheduleUnavailable
	}
	interrupt, err := wireuuid.New()
	if err != nil {
		return nil, err
	}
	queue, err := a.EnqueueComposerPrompt(ctx, msg.ID, msg.Content, EmployeeInput{Sender: &msg.Sender, InterruptID: interrupt}, now, commit)
	if err == nil {
		err = a.ResumeAgentQueueAfterUserSteer()
	}
	return queue, err
}

func (s *LiveSessions) enqueueDormantBossMessage(ctx context.Context, report BossReport, now uint64, commit func(context.Context, *sql.Conn) error) ([]json.RawMessage, error) {
	snapshot, columns, err := s.BeginSessionUpdate(ctx, report.Target)
	if err != nil {
		return nil, err
	}
	if !sessionDetailLoaded(snapshot) || !columns.BossManaged || columns.ArchivedAt != nil || metadataBool(snapshot, "incognito") || metadataBool(snapshot, "quarantined") {
		return nil, errors.New("Boss report target is unavailable")
	}
	candidate, queue, err := appendQueuedAgentMessage(snapshot, report.ID, &report.Sender, report.Content, now, report.Trigger)
	if err != nil {
		return nil, err
	}
	columns.UpdatedAt = now
	change := LiveSessionChange{Expected: snapshot, Candidate: candidate, Columns: columns, agentQueueOnly: true}
	err = s.applySessionChanges(ctx, []LiveSessionChange{change}, nil, func(ctx context.Context, conn *sql.Conn) error {
		link, err := LoadStableLink(ctx, conn, report.Target)
		if err != nil {
			return err
		}
		if link != nil {
			return ErrAgentPromptScheduleUnavailable
		}
		return commit(ctx, conn)
	})
	return queue, err
}

// ReportReference snapshots the original checkout without copying the
// sender's transcript or scanning unrelated tasks.
func (s *LiveSessions) ReportReference(sender string) map[string]string {
	s.mu.Lock()
	defer s.mu.Unlock()
	row := s.sessions[sender]
	projectID := jsonString(row["project_id"])
	if projectID == "" {
		return nil
	}
	for _, project := range s.projects {
		if project.ID != projectID {
			continue
		}
		ref := map[string]string{"projectRoot": project.Path}
		var workspace struct{ Kind, Path string }
		if json.Unmarshal(row["workspace"], &workspace) == nil && workspace.Kind == "worktree" && workspace.Path != "" {
			ref["worktree"] = workspace.Path
		}
		return ref
	}
	return nil
}
