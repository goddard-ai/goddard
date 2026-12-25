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

// PendingRequestSet is a single host observation, not an acknowledgement.
type PendingRequestSet struct {
	RuntimeInstance string     `json:"runtimeInstance"`
	Session         SessionRef `json:"session"`
	Status          string     `json:"-"`
	HighWater       uint64     `json:"highWater"`
	OpenTurns       []string   `json:"openTurns"`
	// Nil means the host did not advertise authoritative working turns.
	WorkingTurns []string                 `json:"workingTurns,omitempty"`
	Requests     []PendingRequestSnapshot `json:"requests"`
}

// PendingRequestSet reads a bounded, atomic host snapshot. Older hosts that
// lack pending-request-set-v1 cannot supply an authoritative recovery view.
func (c *Client) PendingRequestSet(ctx context.Context, epoch uint64, session SessionRef) (PendingRequestSet, error) {
	var empty PendingRequestSet
	raw, err := c.call(ctx, map[string]any{"op": "pendingRequestSet", "epoch": epoch, "session": session}, "pendingRequestSet")
	if err != nil {
		return empty, err
	}
	var envelope struct {
		Snapshot struct {
			RuntimeInstance *string     `json:"runtimeInstance"`
			Session         *SessionRef `json:"session"`
			Status          struct {
				State string `json:"state"`
			} `json:"status"`
			HighWater    *uint64           `json:"highWater"`
			OpenTurns    []string          `json:"openTurns"`
			WorkingTurns json.RawMessage   `json:"workingTurns"`
			Requests     []json.RawMessage `json:"requests"`
		} `json:"snapshot"`
	}
	var required struct {
		Snapshot struct {
			Session struct {
				SessionID  *string `json:"sessionId"`
				Generation *uint64 `json:"generation"`
			} `json:"session"`
		} `json:"snapshot"`
	}
	invalid := func() (PendingRequestSet, error) {
		_ = c.Close()
		return empty, errors.New("invalid runtime pending request set")
	}
	if json.Unmarshal(raw, &envelope) != nil || json.Unmarshal(raw, &required) != nil || required.Snapshot.Session.SessionID == nil || required.Snapshot.Session.Generation == nil || envelope.Snapshot.RuntimeInstance == nil || envelope.Snapshot.Session == nil || *envelope.Snapshot.Session != session || envelope.Snapshot.HighWater == nil || envelope.Snapshot.OpenTurns == nil || envelope.Snapshot.Requests == nil {
		return invalid()
	}
	instance, err := wireuuid.Normalize(*envelope.Snapshot.RuntimeInstance)
	if err != nil {
		return invalid()
	}
	status := envelope.Snapshot.Status.State
	if status != "live" && status != "stopping" && status != "terminated" && status != "exited" && status != "interrupted" {
		return invalid()
	}
	result := PendingRequestSet{RuntimeInstance: instance, Session: session, Status: status, HighWater: *envelope.Snapshot.HighWater, OpenTurns: envelope.Snapshot.OpenTurns, Requests: make([]PendingRequestSnapshot, 0, len(envelope.Snapshot.Requests))}
	turns := make(map[string]bool, len(result.OpenTurns))
	for i, id := range result.OpenTurns {
		normalized, err := wireuuid.Normalize(id)
		if err != nil || turns[normalized] {
			return invalid()
		}
		turns[normalized] = true
		result.OpenTurns[i] = normalized
	}
	if c.SupportsCapability("pending-request-working-turns-v1") {
		if len(envelope.Snapshot.WorkingTurns) == 0 || json.Unmarshal(envelope.Snapshot.WorkingTurns, &result.WorkingTurns) != nil || result.WorkingTurns == nil {
			return invalid()
		}
		working := make(map[string]bool, len(result.WorkingTurns))
		for i, id := range result.WorkingTurns {
			normalized, err := wireuuid.Normalize(id)
			if err != nil || !turns[normalized] || working[normalized] {
				return invalid()
			}
			working[normalized] = true
			result.WorkingTurns[i] = normalized
		}
	}
	seen := make(map[string]bool, len(envelope.Snapshot.Requests))
	for _, item := range envelope.Snapshot.Requests {
		var snapshot PendingRequestSnapshot
		var required struct {
			RequestID *string `json:"requestId"`
		}
		var answer struct {
			State string `json:"state"`
		}
		if json.Unmarshal(item, &snapshot) != nil || json.Unmarshal(item, &required) != nil || required.RequestID == nil || seen[snapshot.RequestID] || json.Unmarshal(snapshot.Answer, &answer) != nil || answer.State == "" {
			return invalid()
		}
		seen[snapshot.RequestID] = true
		result.Requests = append(result.Requests, snapshot)
	}
	return result, nil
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
