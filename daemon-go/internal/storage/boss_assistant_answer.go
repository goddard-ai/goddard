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

// projectBossAssistantAnswer appends a transcript-only reply. Its durable
// report identity allows a completion retry to recognize an existing answer.
func projectBossAssistantAnswer(snapshot sessionFields, report, prompt, answer string, now uint64) (sessionFields, json.RawMessage, error) {
	report, err := wireuuid.Normalize(report)
	if err != nil {
		return nil, nil, err
	}
	prompt, err = wireuuid.Normalize(prompt)
	if err != nil {
		return nil, nil, err
	}
	if !sessionDetailLoaded(snapshot) || !metadataBool(snapshot, "boss_managed") || strings.TrimSpace(answer) == "" {
		return nil, nil, errors.New("Boss Assistant answer target or content is unavailable")
	}
	var messages []map[string]json.RawMessage
	if err = json.Unmarshal(snapshot["messages"], &messages); err != nil {
		return nil, nil, err
	}
	var excerpt string
	for _, message := range messages {
		switch jsonString(message["id"]) {
		case report:
			var notice struct{ Type, Prompt string }
			if json.Unmarshal(message["notice"], &notice) == nil && notice.Type == "bossAnswer" && notice.Prompt == prompt &&
				jsonString(message["role"]) == "assistant" && jsonString(message["content"]) == answer && jsonString(message["turn_id"]) == "" {
				return nil, nil, nil
			}
			return nil, nil, errors.New("Boss Assistant answer identity already exists")
		case prompt:
			content := jsonString(message["content"])
			if raw := message["display_content"]; saveNonNull(raw) {
				content = jsonString(raw)
			}
			line, _, _ := strings.Cut(content, "\n")
			runes := []rune(strings.TrimSuffix(line, "\r"))
			excerpt = string(runes[:min(len(runes), 120)])
		}
	}
	notice := map[string]string{"type": "bossAnswer", "prompt": prompt, "excerpt": excerpt}
	payload, err := json.Marshal(map[string]any{
		"id": report, "role": "assistant", "content": answer, "created_at": now,
		"streaming": false, "notice": notice,
	})
	if err != nil {
		return nil, nil, err
	}
	var entry map[string]json.RawMessage
	if err = json.Unmarshal(payload, &entry); err != nil {
		return nil, nil, err
	}
	candidate := cloneSession(snapshot)
	candidate["messages"], err = json.Marshal(append(messages, entry))
	if err != nil {
		return nil, nil, err
	}
	return candidate, payload, nil
}

// PostBossAssistantAnswer commits a transcript-only reply under the current
// route when attached, or against the idle session baseline otherwise.
func (s *LiveSessions) PostBossAssistantAnswer(ctx context.Context, target, report, prompt, answer string, now uint64, attachment *ManagedStableAttachment, authorize func(context.Context, *sql.Conn) error) (json.RawMessage, error) {
	var row *StableLink
	var epoch uint64
	if attachment != nil {
		attachment.mu.Lock()
		defer attachment.mu.Unlock()
		if attachment.closed || attachment.attachment == nil || attachment.taskID != target {
			return nil, errors.New("Boss Assistant answer route changed")
		}
		value := attachment.attachment.row
		row = &value
		if owner, ok := attachment.owner.(interface {
			Grant() runtimeipc.ControlGrant
		}); ok {
			epoch = owner.Grant().Epoch
		}
	}
	snapshot, columns, err := s.BeginSessionUpdate(ctx, target)
	if err != nil {
		return nil, err
	}
	candidate, payload, err := projectBossAssistantAnswer(snapshot, report, prompt, answer, now)
	if err != nil || candidate == nil {
		return nil, err
	}
	change := LiveSessionChange{Expected: snapshot, Candidate: candidate, Columns: columns, certifyRoute: row, certifyEpoch: epoch}
	err = s.applySessionChanges(ctx, []LiveSessionChange{change}, nil, func(ctx context.Context, conn *sql.Conn) error {
		if row == nil {
			active, err := LoadStableLink(ctx, conn, target)
			if err != nil {
				return err
			}
			if active != nil && active.Status == "live" {
				return errors.New("Boss Assistant answer requires its attached route")
			}
		}
		return validateBossRuntimeWrite(ctx, conn, authorize)
	})
	if err != nil {
		return nil, err
	}
	return payload, nil
}
