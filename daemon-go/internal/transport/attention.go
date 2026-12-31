package transport

import (
	"bytes"
	"encoding/json"
	"strings"
)

// taskAttention preserves one pending event of each kind even after journal
// rollover. Daemon-owned requests survive ordinary turn completion.
type taskAttention struct {
	permission, question, daemonRequest *DriverEvent
	providerQuestion, daemonQuestion    *DriverEvent
}

// attentionSnapshot binds a response to the exact cards present before its
// backend call. A provider may reuse a request ID for a newer opening.
type attentionSnapshot struct {
	session, runtime, id                string
	permission, question, daemonRequest *DriverEvent
	providerQuestion, daemonQuestion    *DriverEvent
}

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
	for _, prefix := range []string{ComputerApprovalPrefix, "agent-ask-", "agent-rename-", "agent-archive-", "plan-finalize-"} {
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
		id, hasID := requestID(event)
		if hasID && strings.HasPrefix(id, "agent-ask-") {
			a.daemonQuestion = a.question
		} else {
			a.providerQuestion = a.question
		}
	case "requestSettled":
		id, hasID := requestID(event)
		if hasID {
			a.resolve(id)
		}
	case "turnFinished", "turnCancelled":
		a.permission = nil
		a.question = nil
		a.providerQuestion = nil
		a.daemonQuestion = nil
	}
}
func (a *taskAttention) resolve(id string) {
	for _, slot := range []**DriverEvent{&a.permission, &a.question, &a.daemonRequest, &a.providerQuestion, &a.daemonQuestion} {
		if *slot != nil {
			if current, ok := requestID(**slot); ok && current == id {
				*slot = nil
			}
		}
	}
	a.revealQuestion()
}

// A single remaining question can be restored after the visible one settles.
func (a *taskAttention) revealQuestion() {
	if a.question != nil {
		return
	}
	if a.providerQuestion == nil {
		a.question = a.daemonQuestion
	} else if a.daemonQuestion == nil {
		a.question = a.providerQuestion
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

// matchesProvider checks the hub's provider cards against the host's ordered
// snapshot. Daemon-owned cards have separate ownership and are not compared.
func (a *taskAttention) matchesProvider(events []DriverEvent) bool {
	var permission, question *DriverEvent
	for _, event := range events {
		id, ok := requestID(event)
		if !ok || isDaemonRequest(id) {
			return false
		}
		switch event.Kind {
		case "permission":
			if permission != nil {
				return false
			}
			permission = cloneDriverEvent(event)
		case "userInputRequested":
			if question != nil {
				return false
			}
			question = cloneDriverEvent(event)
		default:
			return false
		}
	}
	var actualPermission, actualQuestion *DriverEvent
	if a != nil {
		// The desktop has one question slot. Do not pretend a hidden second
		// question was restored just because the latest one matches.
		if a.providerQuestion != nil && a.daemonQuestion != nil {
			return false
		}
		if a.question != a.providerQuestion && a.question != a.daemonQuestion {
			return false
		}
		if a.question == nil && (a.providerQuestion != nil || a.daemonQuestion != nil) {
			return false
		}
		actualPermission, actualQuestion = a.permission, a.providerQuestion
	}
	equal := func(a, b *DriverEvent) bool {
		return a == nil && b == nil || a != nil && b != nil && a.Kind == b.Kind && bytes.Equal(a.Payload, b.Payload)
	}
	return equal(permission, actualPermission) && equal(question, actualQuestion)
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

func (h *Hub) captureAttention(session, runtime, id string) attentionSnapshot {
	h.mu.Lock()
	defer h.mu.Unlock()
	result := attentionSnapshot{session: session, runtime: runtime, id: id}
	if h.active[session] == runtime {
		if a := h.attention[session]; a != nil {
			result.permission, result.question, result.daemonRequest = a.permission, a.question, a.daemonRequest
			result.providerQuestion, result.daemonQuestion = a.providerQuestion, a.daemonQuestion
		}
	}
	return result
}

func (h *Hub) resolveCapturedAttention(snapshot attentionSnapshot) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if active, ok := h.active[snapshot.session]; !ok || active != snapshot.runtime {
		return
	}
	if a := h.attention[snapshot.session]; a != nil {
		for _, pair := range []struct {
			current  **DriverEvent
			captured *DriverEvent
		}{
			{&a.permission, snapshot.permission},
			{&a.question, snapshot.question},
			{&a.daemonRequest, snapshot.daemonRequest},
			{&a.providerQuestion, snapshot.providerQuestion},
			{&a.daemonQuestion, snapshot.daemonQuestion},
		} {
			if pair.captured != nil && *pair.current == pair.captured {
				if id, ok := requestID(*pair.captured); ok && id == snapshot.id {
					*pair.current = nil
				}
			}
		}
		a.revealQuestion()
	}
}

// RestoreAttention sends the latest outstanding cards to one client as
// live-only events, without journaling or notifying other subscribers.
func (h *Hub) RestoreAttention(session, runtime string, target *Subscription) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if a := h.attention[session]; a != nil {
		for _, event := range a.snapshot() {
			if !h.emitToLocked(session, runtime, event, target) {
				return
			}
		}
	}
}
