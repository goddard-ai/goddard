package runtimeipc

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// ForwardedRequest is host-owned ingress evidence. Subject can contain private
// agent data and must not be logged. Delivery does not authorize re-execution.
type ForwardedRequest struct {
	RequestID  string          `json:"requestId"`
	Session    SessionRef      `json:"session"`
	GrantID    string          `json:"grantId"`
	Class      string          `json:"class"`
	Subject    json.RawMessage `json:"subject"`
	DeadlineMS uint64          `json:"deadlineMs"`
}

// ServiceDrain preserves request identities and deadlines across reconnects.
// The host may redeliver forwarded work, so callers must use durable receipts
// before executing any effect; draining alone is not an execution grant.
func (c *Client) ServiceDrain(ctx context.Context, epoch, waitMS uint64) ([]ForwardedRequest, error) {
	raw, err := c.call(ctx, map[string]any{"op": "serviceDrain", "epoch": epoch, "waitMs": waitMS}, "forwarded")
	if err != nil {
		return nil, err
	}
	var envelope struct {
		Requests json.RawMessage `json:"requests"`
	}
	var entries []json.RawMessage
	if json.Unmarshal(raw, &envelope) != nil || len(envelope.Requests) == 0 || string(envelope.Requests) == "null" || json.Unmarshal(envelope.Requests, &entries) != nil {
		_ = c.Close()
		return nil, errors.New("invalid runtime forwarded requests")
	}
	requests := make([]ForwardedRequest, 0, len(entries))
	for _, entry := range entries {
		var request ForwardedRequest
		var required struct {
			Session *struct {
				SessionID  *string `json:"sessionId"`
				Generation *uint64 `json:"generation"`
			} `json:"session"`
			Deadline *uint64 `json:"deadlineMs"`
		}
		if json.Unmarshal(entry, &request) != nil || json.Unmarshal(entry, &required) != nil || required.Session == nil || required.Session.SessionID == nil || required.Session.Generation == nil || required.Deadline == nil || len(request.Subject) == 0 || (request.Class != "cli" && request.Class != "mcp" && request.Class != "callback") {
			_ = c.Close()
			return nil, errors.New("invalid runtime forwarded request")
		}
		if _, err := wireuuid.Normalize(request.RequestID); err != nil {
			_ = c.Close()
			return nil, errors.New("invalid runtime forwarded request")
		}
		if _, err := wireuuid.Normalize(request.Session.SessionID); err != nil {
			_ = c.Close()
			return nil, errors.New("invalid runtime forwarded request")
		}
		if _, err := wireuuid.Normalize(request.GrantID); err != nil {
			_ = c.Close()
			return nil, errors.New("invalid runtime forwarded request")
		}
		requests = append(requests, request)
	}
	return requests, nil
}

// ServiceResult reports an already-recorded outcome. A transport failure may
// follow host acceptance; callers must retain their receipt and never rerun
// the effect merely because the reply was lost.
func (c *Client) ServiceResult(ctx context.Context, epoch uint64, requestID string, outcome json.RawMessage) (json.RawMessage, error) {
	var kind struct {
		Outcome string          `json:"outcome"`
		Result  json.RawMessage `json:"result"`
		Detail  *string         `json:"detail"`
	}
	if _, err := wireuuid.Normalize(requestID); err != nil || json.Unmarshal(outcome, &kind) != nil || !((kind.Outcome == "completed" && len(kind.Result) > 0) || ((kind.Outcome == "failed" || kind.Outcome == "uncertain") && kind.Detail != nil)) {
		return nil, errors.New("invalid runtime ingress outcome")
	}
	raw, err := c.call(ctx, map[string]any{"op": "serviceResult", "epoch": epoch, "requestId": requestID, "outcome": outcome}, "ingress")
	if err != nil {
		return nil, err
	}
	var envelope struct {
		Record json.RawMessage `json:"record"`
	}
	var record struct {
		RequestID   string          `json:"requestId"`
		Disposition json.RawMessage `json:"disposition"`
	}
	var disposition struct {
		State string `json:"state"`
	}
	if json.Unmarshal(raw, &envelope) != nil || json.Unmarshal(envelope.Record, &record) != nil || record.RequestID != requestID || json.Unmarshal(record.Disposition, &disposition) != nil || (disposition.State != "completed" && disposition.State != "failed" && disposition.State != "refused" && disposition.State != "expired" && disposition.State != "uncertain") {
		_ = c.Close()
		return nil, errors.New("invalid runtime ingress result")
	}
	return envelope.Record, nil
}
