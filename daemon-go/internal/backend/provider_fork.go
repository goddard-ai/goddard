package backend

import (
	"context"
	"encoding/json"
	"errors"
)

type providerForkRequest struct {
	Provider  string
	Binary    *string
	SessionID *string `json:"session_id"`
	ResumeAt  *string `json:"resume_at"`
	TurnCount *uint64 `json:"turn_count"`
	Title     *string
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
