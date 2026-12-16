package transport

import (
	"bytes"
	"encoding/json"
	"strings"
)

// taskAttention preserves one pending event of each kind even after journal
// rollover. Daemon-owned requests survive ordinary turn completion.
type taskAttention struct{ permission, question, daemonRequest *DriverEvent }

func requestID(event DriverEvent) (string, bool) {
	var payload map[string]json.RawMessage
	if json.Unmarshal(event.Payload, &payload) != nil {
		return "", false
	}
	raw, ok := payload["requestId"]
	if !ok {
		return "", false
	}
	var id string
	if json.Unmarshal(raw, &id) != nil || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		return "", false
	}
	return id, true
}
func cloneDriverEvent(event DriverEvent) *DriverEvent {
	copy := event
	copy.Payload = append(json.RawMessage(nil), event.Payload...)
	return &copy
}
func isDaemonRequest(id string) bool {
	for _, prefix := range []string{"agent-ask-", "agent-rename-", "agent-archive-", "plan-finalize-"} {
		if strings.HasPrefix(id, prefix) {
			return true
		}
	}
	return false
}
func (a *taskAttention) apply(event DriverEvent) {
	switch event.Kind {
	case "permission":
		id, hasID := requestID(event)
		if hasID && isDaemonRequest(id) {
			a.daemonRequest = cloneDriverEvent(event)
		} else {
			a.permission = cloneDriverEvent(event)
		}
	case "userInputRequested":
		a.question = cloneDriverEvent(event)
	case "requestSettled":
		id, hasID := requestID(event)
		if hasID {
			a.resolve(id)
		}
	case "turnFinished", "turnCancelled":
		a.permission = nil
		a.question = nil
	}
}
func (a *taskAttention) resolve(id string) {
	for _, slot := range []**DriverEvent{&a.permission, &a.question, &a.daemonRequest} {
		if *slot != nil {
			if current, ok := requestID(**slot); ok && current == id {
				*slot = nil
			}
		}
	}
}
func (a *taskAttention) snapshot() []DriverEvent {
	var result []DriverEvent
	for _, event := range []*DriverEvent{a.permission, a.question, a.daemonRequest} {
		if event != nil {
			result = append(result, *cloneDriverEvent(*event))
		}
	}
	return result
}

// ResolveAttention is called only after a successful response, clarification,
// or cancellation command executes. Failed or cached commands must not clear it.
func (h *Hub) ResolveAttention(session, id string) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if a := h.attention[session]; a != nil {
		a.resolve(id)
	}
}

// RestoreAttention sends the latest outstanding cards to one client as
// live-only events, without journaling or notifying other subscribers.
func (h *Hub) RestoreAttention(session, runtime string, target *Subscription) {
	h.mu.Lock()
	var events []DriverEvent
	if a := h.attention[session]; a != nil {
		events = a.snapshot()
	}
	h.mu.Unlock()
	for _, event := range events {
		h.EmitTo(session, runtime, event, target)
	}
}
