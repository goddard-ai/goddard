package runtimeipc

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// SessionRef identifies a particular provider generation.
type SessionRef struct {
	SessionID  string `json:"sessionId"`
	Generation uint64 `json:"generation"`
}

// ActionEnvelope retains the host-issued retry window and caller-assigned
// command ID. Action uses the host's canonical action JSON vocabulary.
type ActionEnvelope struct {
	Namespace       string          `json:"namespace"`
	RuntimeInstance string          `json:"runtimeInstance"`
	Epoch           uint64          `json:"epoch"`
	RetryWindowID   string          `json:"retryWindowId"`
	CommandID       string          `json:"commandId"`
	Session         *SessionRef     `json:"session,omitempty"`
	Action          json.RawMessage `json:"action"`
}

type CommandReceipt struct {
	CommandID   string          `json:"commandId"`
	Disposition json.RawMessage `json:"disposition"`
}

// PendingRequestSnapshot retains the original provider opening and its
// answer-delivery state. A non-pending answer must not be sent again.
type PendingRequestSnapshot struct {
	RequestID string          `json:"requestId"`
	Answer    json.RawMessage `json:"answer"`
	Opened    json.RawMessage `json:"opened"`
}

// PendingRequest reads one original native request under the current epoch.
// Nil means the host no longer has an unconsumed request with this identity.
func (c *Client) PendingRequest(ctx context.Context, epoch uint64, session SessionRef, requestID string) (*PendingRequestSnapshot, error) {
	raw, err := c.call(ctx, map[string]any{"op": "pendingRequest", "epoch": epoch, "session": session, "requestId": requestID}, "pendingRequest")
	if err != nil {
		return nil, err
	}
	var envelope struct {
		Request json.RawMessage `json:"request"`
	}
	if json.Unmarshal(raw, &envelope) != nil || len(envelope.Request) == 0 {
		_ = c.Close()
		return nil, errors.New("invalid runtime pending request response")
	}
	if string(envelope.Request) == "null" {
		return nil, nil
	}
	var snapshot PendingRequestSnapshot
	var required struct {
		RequestID *string `json:"requestId"`
	}
	var answer struct {
		State string `json:"state"`
	}
	if json.Unmarshal(envelope.Request, &snapshot) != nil || json.Unmarshal(envelope.Request, &required) != nil || required.RequestID == nil || snapshot.RequestID != requestID || json.Unmarshal(snapshot.Answer, &answer) != nil || answer.State == "" {
		_ = c.Close()
		return nil, errors.New("invalid runtime pending request")
	}
	return &snapshot, nil
}

type EventCursor struct {
	SessionID  string `json:"sessionId"`
	Generation uint64 `json:"generation"`
	Applied    uint64 `json:"applied"`
}

// EventPage keeps event payloads intact for the daemon's provider-specific
// projector. HighWater is not an acknowledgement: a page can be truncated.
type EventPage struct {
	Events        []json.RawMessage `json:"events"`
	HighWater     uint64            `json:"highWater"`
	RetainedFloor uint64            `json:"retainedFloor"`
}

// Execute sends exactly one attempt. An I/O error does not prove the host
// failed to dispatch; reconnect and use Command to recover recorded truth.
func (c *Client) Execute(ctx context.Context, envelope ActionEnvelope) (CommandReceipt, error) {
	raw, err := c.call(ctx, map[string]any{"op": "execute", "envelope": envelope}, "receipt")
	if err != nil {
		return CommandReceipt{}, err
	}
	return c.receipt(raw, envelope.CommandID)
}

// Command retrieves a recorded command after an uncertain response. A nil
// receipt means the host did not return a retained receipt; it does not by
// itself authorize creating a new command identity or resending an action.
func (c *Client) Command(ctx context.Context, commandID string) (*CommandReceipt, error) {
	raw, err := c.call(ctx, map[string]any{"op": "command", "commandId": commandID}, "command")
	if err != nil {
		return nil, err
	}
	var envelope struct {
		Receipt json.RawMessage `json:"receipt"`
	}
	if json.Unmarshal(raw, &envelope) != nil || len(envelope.Receipt) == 0 {
		_ = c.Close()
		return nil, errors.New("invalid runtime command response")
	}
	if string(envelope.Receipt) == "null" {
		return nil, nil
	}
	receipt, err := c.receipt(raw, commandID)
	if err != nil {
		return nil, err
	}
	return &receipt, nil
}

func (c *Client) receipt(raw json.RawMessage, expectedID string) (CommandReceipt, error) {
	var envelope struct {
		Receipt CommandReceipt `json:"receipt"`
	}
	var disposition struct {
		State string `json:"state"`
	}
	if json.Unmarshal(raw, &envelope) == nil {
		actual, actualErr := wireuuid.Normalize(envelope.Receipt.CommandID)
		expected, expectedErr := wireuuid.Normalize(expectedID)
		if actualErr == nil && expectedErr == nil && actual == expected && json.Unmarshal(envelope.Receipt.Disposition, &disposition) == nil && disposition.State != "" {
			return envelope.Receipt, nil
		}
	}
	_ = c.Close()
	return CommandReceipt{}, errors.New("invalid runtime command receipt")
}

// Events reads a page without advancing or acknowledging the durable cursor.
func (c *Client) Events(ctx context.Context, epoch uint64, cursor EventCursor, waitMS uint64) (EventPage, error) {
	var page struct {
		Page *struct {
			Events        *[]json.RawMessage `json:"events"`
			HighWater     *uint64            `json:"highWater"`
			RetainedFloor *uint64            `json:"retainedFloor"`
		} `json:"page"`
	}
	raw, err := c.call(ctx, map[string]any{"op": "events", "epoch": epoch, "cursor": cursor, "waitMs": waitMS}, "page")
	if err != nil {
		return EventPage{}, err
	}
	if json.Unmarshal(raw, &page) != nil || page.Page == nil || page.Page.Events == nil || page.Page.HighWater == nil || page.Page.RetainedFloor == nil {
		_ = c.Close()
		return EventPage{}, errors.New("invalid runtime event page")
	}
	return EventPage{Events: *page.Page.Events, HighWater: *page.Page.HighWater, RetainedFloor: *page.Page.RetainedFloor}, nil
}

// Acknowledge may be called only after the caller durably applies all events
// through cursor.Applied. The host may discard acknowledged events.
func (c *Client) Acknowledge(ctx context.Context, epoch uint64, cursor EventCursor) error {
	_, err := c.call(ctx, map[string]any{"op": "acknowledge", "epoch": epoch, "cursor": cursor}, "ok")
	return err
}
