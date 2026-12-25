package transport

import (
	"context"
	"encoding/json"
)

type subscriptionContextKey struct{}

func withSubscription(ctx context.Context, sub *Subscription) context.Context {
	return context.WithValue(ctx, subscriptionContextKey{}, sub)
}

// SubscriptionFromContext identifies the connection that issued a request.
func SubscriptionFromContext(ctx context.Context) *Subscription {
	sub, _ := ctx.Value(subscriptionContextKey{}).(*Subscription)
	return sub
}

// TaskViewsEnabled reports whether this connection opted into task views.
func (h *Hub) TaskViewsEnabled(sub *Subscription) bool {
	if h == nil || sub == nil || sub.owner != h {
		return false
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	state, ok := h.subscribers[sub.id]
	return ok && state.views != nil
}

// TaskViewInterest controls a connection's live task detail and payload size.
type TaskViewInterest struct {
	Generation         uint64
	Detail             bool
	Compact            bool
	Recovery           bool
	ProviderReset      bool
	PendingAgentAsk    string
	PendingAgentRename string
}

// SupportsHistoricalRecovery verifies that this connection negotiated the
// experimental invalidation and replay-gap contract.
func (h *Hub) SupportsHistoricalRecovery(target *Subscription) bool {
	if target == nil || target.owner != h {
		return false
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	sub := h.subscribers[target.id]
	return sub != nil && sub.historicalTranscriptInvalidation
}

// SetTaskView updates only the target connection. Older or repeated generations
// are ignored so delayed interest changes cannot undo a newer selection.
func (h *Hub) SetTaskView(target *Subscription, session string, interest TaskViewInterest) bool {
	if target == nil || target.owner != h {
		return false
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	return h.setTaskViewLocked(target, session, interest)
}

// SetTaskViewAndSend installs an interest and queues its one-shot snapshot
// atomically with respect to event broadcast and other interest updates.
func (h *Hub) SetTaskViewAndSend(target *Subscription, session, runtime string, interest TaskViewInterest, event DriverEvent) bool {
	if target == nil || target.owner != h {
		return false
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	sub := h.subscribers[target.id]
	if sub == nil || (sub.filter != "" && sub.filter != session) {
		return false
	}
	if h.active[session] != runtime || !h.setTaskViewLocked(target, session, interest) {
		return false
	}
	if !sub.accepts(SequencedEvent{SessionID: session, Event: event}) {
		return false
	}
	key := eventKey{session, runtime}
	item := h.sequenceEvent(key, event)
	h.recordUnreplayed(key, item.Sequence)
	h.deliver(target.id, item)
	_, delivered := h.subscribers[target.id]
	return delivered
}

func (h *Hub) setTaskViewLocked(target *Subscription, session string, interest TaskViewInterest) bool {
	sub, ok := h.subscribers[target.id]
	if !ok {
		return false
	}
	if sub.views == nil {
		sub.views = make(map[string]TaskViewInterest)
	}
	if session != nilRequestID {
		if current, ok := sub.views[session]; ok && current.Generation >= interest.Generation {
			return false
		}
		sub.views[session] = interest
	}
	return true
}

// EmitTaskViewControl targets only the still-current view that requested it.
func (h *Hub) EmitTaskViewControl(target *Subscription, session, runtime string, generation uint64, event DriverEvent) bool {
	if target == nil || target.owner != h {
		return false
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	sub := h.subscribers[target.id]
	if sub == nil || h.active[session] != runtime {
		return false
	}
	view, ok := sub.views[session]
	if !ok || view.Generation != generation {
		return false
	}
	return h.emitToLocked(session, runtime, event, target)
}

// NeedsSettlementSnapshot reports whether a connection has explicitly hidden
// this task's detail and therefore needs a one-shot settlement projection.
func (h *Hub) NeedsSettlementSnapshot(session string) bool {
	h.mu.Lock()
	defer h.mu.Unlock()
	for _, sub := range h.subscribers {
		if view, ok := sub.views[session]; ok && !view.Detail {
			return true
		}
	}
	return false
}

func isTaskDetail(event DriverEvent) bool {
	switch event.Kind {
	case "textDelta", "reasoningDelta", "activity", "usageUpdated", "historicalTranscriptSnapshot":
		return true
	case "richActivity":
		var obj map[string]json.RawMessage
		_ = json.Unmarshal(event.Payload, &obj)
		var tool string
		_ = json.Unmarshal(obj["tool_name"], &tool)
		return tool != "boss_summon" && tool != "memory_record"
	case "backgroundWork":
		var obj struct {
			Type string `json:"type"`
		}
		_ = json.Unmarshal(event.Payload, &obj)
		return obj.Type == "outputDelta"
	default:
		return false
	}
}
func (s *hubSubscriber) accepts(item SequencedEvent) bool {
	if s.filter != "" {
		return s.filter == item.SessionID
	}
	if s.views != nil && isTaskDetail(item.Event) {
		view, ok := s.views[item.SessionID]
		return ok && view.Detail
	}
	return true
}

// projectBroadcast mirrors Rust's ordered projection branches. Targeted and
// terminal-owner delivery use only accepts, matching the original hub.
func (s *hubSubscriber) projectBroadcast(item SequencedEvent) SequencedEvent {
	view, hasView := s.views[item.SessionID]
	switch {
	case s.views != nil && item.Event.Kind == "backgroundWork" && (!hasView || !view.Detail):
		item.Event.Payload = redactOutput(item.Event.Payload)
	case s.views != nil && (item.Event.Kind == "activity" || item.Event.Kind == "richActivity") && hasView && view.Detail && view.Compact:
		item.Event.Payload = removePayloadFields(item.Event.Payload, "output", "arguments", "detail", "reasoning", "fileChanges", "imageUrls")
	case !hasView || s.views == nil || view.Detail:
		item.Event.Payload = withoutSnapshot(item.Event.Payload)
	}
	return item
}
func removePayloadFields(raw json.RawMessage, keys ...string) json.RawMessage {
	var obj map[string]json.RawMessage
	if json.Unmarshal(raw, &obj) != nil || obj == nil {
		return raw
	}
	changed := false
	for _, key := range keys {
		if _, ok := obj[key]; ok {
			delete(obj, key)
			changed = true
		}
	}
	if !changed {
		return raw
	}
	out, err := json.Marshal(obj)
	if err != nil {
		return raw
	}
	return out
}
func redactOutput(raw json.RawMessage) json.RawMessage {
	var obj map[string]json.RawMessage
	if json.Unmarshal(raw, &obj) != nil || obj == nil {
		return raw
	}
	changed := false
	if _, ok := obj["output"]; ok {
		obj["output"] = json.RawMessage("null")
		changed = true
	}
	if items, ok := obj["items"]; ok {
		var array []json.RawMessage
		if json.Unmarshal(items, &array) == nil && array != nil {
			for i, item := range array {
				var entry map[string]json.RawMessage
				if json.Unmarshal(item, &entry) != nil || entry == nil {
					continue
				}
				entry["output"] = json.RawMessage("null")
				encoded, err := json.Marshal(entry)
				if err == nil {
					array[i] = encoded
					changed = true
				}
			}
			if encoded, err := json.Marshal(array); err == nil {
				obj["items"] = encoded
			}
		}
	}
	if !changed {
		return raw
	}
	out, err := json.Marshal(obj)
	if err != nil {
		return raw
	}
	return out
}
