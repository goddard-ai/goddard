package storage

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// CounselNote joins the visible decision or receipt to the roster write.
// Only approvals also park a hidden agent instruction for Counsel itself.
type CounselNote struct {
	Session, Text, Resume string
	Now                   uint64
}

func (s *LiveSessions) CommitCounselNote(ctx context.Context, a *ManagedStableAttachment, note CounselNote, commit func(context.Context, *sql.Conn) error) ([]json.RawMessage, error) {
	var change LiveSessionChange
	if commit == nil || note.Text == "" {
		return nil, errors.New("invalid Counsel note")
	}
	if a != nil {
		a.mu.Lock()
		defer a.mu.Unlock()
		if a.closed || a.taskID != note.Session || a.manager == nil || a.attachment == nil || a.attachment.live != s {
			return nil, ErrAgentPromptScheduleUnavailable
		}
		a.manager.mu.Lock()
		current := a.manager.attachments[note.Session] == a
		a.manager.mu.Unlock()
		owner, ok := a.owner.(interface {
			Grant() runtimeipc.ControlGrant
		})
		if !current || !ok {
			return nil, ErrAgentPromptScheduleUnavailable
		}
		a.attachment.mu.Lock()
		link := a.attachment.row
		stopped := a.attachment.stopped || a.attachment.gate.terminated
		a.attachment.mu.Unlock()
		if stopped {
			return nil, ErrAgentPromptScheduleUnavailable
		}
		change.certifyRoute = &link
		change.certifyEpoch = owner.Grant().Epoch
		change.bossQueueReceipt = true
	}
	row, cols, err := s.BeginSessionUpdate(ctx, note.Session)
	if err != nil {
		return nil, err
	}
	if row == nil || !sessionDetailLoaded(row) || !cols.BossManaged || cols.ArchivedAt != nil || cols.Planning != nil || cols.FriendPeerID != nil || metadataBool(row, "incognito") || metadataBool(row, "quarantined") {
		return nil, errors.New("Counsel chat is unavailable")
	}
	candidate := cloneSession(row)
	id, err := wireuuid.New()
	if err != nil {
		return nil, err
	}
	var messages []json.RawMessage
	if json.Unmarshal(row["messages"], &messages) != nil || messages == nil {
		return nil, errors.New("invalid Counsel transcript")
	}
	message, err := json.Marshal(map[string]any{"id": id, "role": "assistant", "content": note.Text, "created_at": note.Now, "streaming": false})
	if err != nil {
		return nil, err
	}
	candidate["messages"], err = json.Marshal(append(messages, message))
	if err != nil {
		return nil, err
	}
	if note.Resume != "" {
		queueID, err := wireuuid.New()
		if err != nil {
			return nil, err
		}
		candidate, _, err = appendAgentMessage(candidate, queueID, nil, note.Resume, note.Now)
		if err != nil {
			return nil, err
		}
		var queue []sessionFields
		if json.Unmarshal(candidate["queued_messages"], &queue) != nil || len(queue) == 0 {
			return nil, errors.New("invalid Counsel approval queue")
		}
		queue[len(queue)-1]["hidden"] = json.RawMessage("true")
		candidate["queued_messages"], err = json.Marshal(queue)
		if err != nil {
			return nil, err
		}
	}
	cols.UpdatedAt = max(cols.UpdatedAt, note.Now)
	candidate["updated_at"], _ = json.Marshal(cols.UpdatedAt)
	queue, err := agentQueueEntries(candidate)
	if err != nil {
		return nil, err
	}
	change.Expected, change.Candidate, change.Columns = row, candidate, cols
	err = s.applySessionChanges(ctx, []LiveSessionChange{change}, nil, func(ctx context.Context, conn *sql.Conn) error {
		if a == nil {
			link, err := LoadStableLink(ctx, conn, note.Session)
			if err != nil {
				return err
			}
			if link != nil {
				return ErrAgentPromptScheduleUnavailable
			}
		}
		return commit(ctx, conn)
	})
	return queue, err
}

func (s *LiveSessions) CounselQueueReady(ctx context.Context, task string, row sessionFields, authorize CounselQueueAuthority) (bool, error) {
	if !metadataBool(row, "boss_managed") || metadataBool(row, "incognito") || metadataBool(row, "quarantined") {
		return false, nil
	}
	var turns []sessionFields
	if json.Unmarshal(row["turns"], &turns) != nil {
		return false, nil
	}
	stopped := false
	if n := len(turns); n > 0 {
		last := turns[n-1]
		status := jsonString(last["status"])
		stopped = status == "interrupted" && jsonString(last["interruption"]) == "you"
		if status == "running" {
			return false, nil
		}
	}
	queue, err := agentQueueEntries(row)
	if err != nil || len(queue) == 0 {
		return false, err
	}
	first, ok := decodeQueuedMessage(queue[0])
	if !ok || first["report_trigger"] != nil {
		return false, nil
	}
	source, _ := first["source"].(map[string]any)
	agent, _ := source["agent"].(map[string]any)
	if agent == nil {
		return false, nil
	}
	prompt := SubmittedPrompt{MessageID: first["id"].(string), Message: first["content"].(string), Hidden: first["hidden"] == true}
	if sender, ok := agent["sentBy"].(string); ok {
		prompt.SentByTask = &sender
	} else if stopped || !prompt.Hidden {
		return false, nil
	}
	conn, err := s.db.Conn(ctx)
	if err != nil {
		return false, err
	}
	defer conn.Close()
	if _, err = conn.ExecContext(ctx, "BEGIN"); err != nil {
		return false, err
	}
	defer conn.ExecContext(context.WithoutCancel(ctx), "ROLLBACK")
	return authorize(ctx, conn, task, prompt)
}
