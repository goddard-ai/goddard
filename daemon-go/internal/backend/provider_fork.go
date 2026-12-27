package backend

import (
	"context"
	"encoding/json"
	"errors"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

type providerForkRequest struct {
	Source      *nativeHistory
	CWD         *string
	ThreadID    *string `json:"thread_id"`
	ForkContext *string `json:"fork_context"`
	Provider    string
	Binary      *string
	SessionID   *string `json:"session_id"`
	ResumeAt    *string `json:"resume_at"`
	TurnCount   *uint64 `json:"turn_count"`
	Title       *string
}

type providerForkResult struct {
	Cursor         map[string]string `json:"cursor"`
	MessageIDs     map[string]string `json:"messageIds,omitempty"`
	SourceResumeAt string            `json:"sourceResumeAt,omitempty"`
}

func (b *FixtureProviderProbeBackend) forkProviderSession(ctx context.Context, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "request")
	if err != nil {
		return nil, err
	}
	var req providerForkRequest
	if json.Unmarshal(fields["request"], &req) != nil || req.TurnCount == nil {
		return nil, errors.New("invalid provider fork request")
	}
	var result providerForkResult
	switch req.Provider {
	case "openCode", "openCode2":
		if req.SessionID == nil || req.Binary == nil {
			return nil, errors.New("invalid OpenCode fork request")
		}
		result.Cursor, err = forkOpenCodeSession(ctx, *req.SessionID, *req.TurnCount)
	case "cursor":
		if req.Source == nil {
			return nil, errors.New("missing Cursor fork source")
		}
		result.Cursor, err = forkCursorContext(req.Source, *req.TurnCount)
	case "amp":
		if req.CWD == nil || req.ThreadID == nil || req.Binary == nil {
			return nil, errors.New("invalid Amp fork request")
		}
		result.Cursor, err = b.forkAmpSession(ctx, req)
	case "copilot":
		if req.SessionID == nil || req.CWD == nil || req.Binary == nil || req.Title == nil {
			return nil, errors.New("invalid Copilot fork request")
		}
		result.Cursor, err = b.forkCopilotSession(ctx, req)
	case "grok":
		if req.SessionID == nil || req.CWD == nil || req.Binary == nil {
			return nil, errors.New("invalid Grok fork request")
		}
		result.Cursor, err = b.forkGrokSession(ctx, *req.Binary, *req.CWD, *req.SessionID, *req.TurnCount)
	case "muse":
		if req.SessionID == nil || req.Binary == nil || *req.Binary == "" {
			return nil, errors.New("invalid Muse fork request")
		}
		result.Cursor, err = b.forkMuseSession(ctx, *req.Binary, *req.SessionID, *req.TurnCount)
	case "claude":
		if req.SessionID == nil || req.Title == nil {
			return nil, errors.New("invalid Claude fork request")
		}
		result, err = forkClaudeSession(ctx, *req.SessionID, req.ResumeAt, *req.TurnCount, *req.Title)
	default:
		return nil, errors.New("native fork unavailable for this provider")
	}
	if err != nil {
		return nil, err
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "providerSessionForked", "result": result}})
}

// Cursor has no native fork command. Its next prompt starts a new session
// seeded with the retained user and assistant text.
func forkCursorContext(source *nativeHistory, count uint64) (map[string]string, error) {
	if count > uint64(len(source.Turns)) {
		return nil, errors.New("Cursor fork exceeds source turn count")
	}
	keep := map[string]bool{}
	for _, turn := range source.Turns[:count] {
		keep[turn.ID] = true
	}
	type message struct {
		Role    string `json:"role"`
		Content string `json:"content"`
	}
	var messages []message
	for _, m := range source.Messages {
		if m.TurnID == nil || !keep[*m.TurnID] || strings.TrimSpace(m.Content) == "" || (m.Role != "assistant" && m.Role != "user") {
			continue
		}
		messages = append(messages, message{m.Role, m.Content})
	}
	cursor := map[string]string{"provider": "cursor", "sessionId": ""}
	if len(messages) > 0 {
		raw, err := json.Marshal(messages)
		if err != nil {
			return nil, err
		}
		cursor["forkContext"], err = storage.OrderedProviderJSON(raw)
		if err != nil {
			return nil, err
		}
	}
	return cursor, nil
}
