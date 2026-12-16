package transport

import (
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"math"
	"sync"
)

const maxReplayEvents = 2048
const maxSubscriberMessages = 16384

// DriverEvent is the protocol's provider event envelope.
type DriverEvent struct {
	Kind    string          `json:"kind"`
	Payload json.RawMessage `json:"payload"`
}
type SequencedEvent struct {
	SessionID string      `json:"sessionId"`
	RuntimeID string      `json:"runtimeId"`
	Epoch     string      `json:"epoch"`
	Sequence  uint64      `json:"sequence"`
	Event     DriverEvent `json:"event"`
}
type replayJournal struct {
	events []SequencedEvent
	start  int
}

type eventKey struct{ session, runtime string }
type Subscription struct {
	Events <-chan SequencedEvent
	Kicked <-chan struct{}
	id     uint64
	owner  *Hub
}
type hubSubscriber struct {
	events chan SequencedEvent
	kicked chan struct{}
	filter string
}

// Hub owns replay journals and bounded live-event subscriptions. Task-view
// projection and terminal ownership are not yet implemented by this type.
type Hub struct {
	mu          sync.Mutex
	epoch       string
	nextID      uint64
	active      map[string]string
	sequences   map[eventKey]uint64
	journals    map[eventKey]*replayJournal
	subscribers map[uint64]*hubSubscriber
}

func NewHub() (*Hub, error) {
	var b [16]byte
	if _, err := rand.Read(b[:]); err != nil {
		return nil, err
	}
	b[6] = (b[6] & 0x0f) | 0x40
	b[8] = (b[8] & 0x3f) | 0x80
	v := hex.EncodeToString(b[:])
	epoch := v[:8] + "-" + v[8:12] + "-" + v[12:16] + "-" + v[16:20] + "-" + v[20:]
	return &Hub{epoch: epoch, active: make(map[string]string), sequences: make(map[eventKey]uint64), journals: make(map[eventKey]*replayJournal), subscribers: make(map[uint64]*hubSubscriber)}, nil
}

func (h *Hub) BeginRuntime(session, runtime string) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if previous, ok := h.active[session]; ok {
		if previous == runtime {
			return
		}
		h.emitLocked(session, previous, DriverEvent{Kind: "processExited", Payload: json.RawMessage("null")}, false)
	}
	h.active[session] = runtime
	h.clearSession(session)
}
func (h *Hub) EndRuntime(session string, runtime *string) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if runtime != nil {
		active, ok := h.active[session]
		if !ok || active != *runtime {
			return
		}
	}
	delete(h.active, session)
	h.clearSession(session)
}
func (h *Hub) clearSession(session string) {
	for key := range h.sequences {
		if key.session == session {
			delete(h.sequences, key)
		}
	}
	for key := range h.journals {
		if key.session == session {
			delete(h.journals, key)
		}
	}
}

// Emit drops events from retired runtimes. Callers select replayable for local
// events; the replay journal strips transient task snapshots.
func (h *Hub) Emit(session, runtime string, event DriverEvent, replayable bool) {
	h.mu.Lock()
	defer h.mu.Unlock()
	h.emitLocked(session, runtime, event, replayable)
}
func (h *Hub) emitLocked(session, runtime string, event DriverEvent, replayable bool) {
	if active, ok := h.active[session]; !ok || active != runtime {
		return
	}
	key := eventKey{session, runtime}
	sequence := h.sequences[key]
	if sequence < math.MaxUint64 {
		sequence++
	}
	h.sequences[key] = sequence
	event.Payload = append(json.RawMessage(nil), event.Payload...)
	item := SequencedEvent{SessionID: session, RuntimeID: runtime, Epoch: h.epoch, Sequence: sequence, Event: event}
	if replayable {
		stored := item
		stored.Event.Payload = withoutSnapshot(item.Event.Payload)
		journal := h.journals[key]
		if journal == nil {
			journal = &replayJournal{}
			h.journals[key] = journal
		}
		if len(journal.events) < maxReplayEvents {
			journal.events = append(journal.events, stored)
		} else {
			journal.events[journal.start] = stored
			journal.start = (journal.start + 1) % maxReplayEvents
		}
	}
	for id, sub := range h.subscribers {
		if sub.filter != "" && sub.filter != session {
			continue
		}
		select {
		case sub.events <- item:
		default:
			delete(h.subscribers, id)
			close(sub.kicked)
		}
	}
}
func withoutSnapshot(raw json.RawMessage) json.RawMessage {
	var obj map[string]json.RawMessage
	if json.Unmarshal(raw, &obj) != nil || obj == nil {
		return append(json.RawMessage(nil), raw...)
	}
	if _, ok := obj["taskSnapshot"]; !ok {
		return append(json.RawMessage(nil), raw...)
	}
	delete(obj, "taskSnapshot")
	out, err := json.Marshal(obj)
	if err != nil {
		return append(json.RawMessage(nil), raw...)
	}
	return out
}

// Subscribe registers and queues replay atomically with respect to live emits.
// Agent admissions are refused so their scoped tokens cannot access the hub.
func (h *Hub) Subscribe(admission Admission, filter string) (*Subscription, error) {
	if !admission.ReceivesEvents() {
		return nil, errors.New("agent credentials cannot subscribe to events")
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	id := h.nextID
	if h.nextID < math.MaxUint64 {
		h.nextID++
	}
	sub := &hubSubscriber{events: make(chan SequencedEvent, maxSubscriberMessages), kicked: make(chan struct{}), filter: filter}
	h.subscribers[id] = sub
	for key, journal := range h.journals {
		if filter != "" && filter != key.session {
			continue
		}
		var sequence uint64
		for _, cursor := range admission.ResumeFrom {
			if cursor.SessionID == key.session && cursor.RuntimeID == key.runtime && cursor.Epoch == h.epoch {
				sequence = cursor.Sequence
				break
			}
		}
		for i := 0; i < len(journal.events); i++ {
			event := journal.events[(journal.start+i)%len(journal.events)]
			if event.Sequence <= sequence {
				continue
			}
			select {
			case sub.events <- event:
			default:
				return &Subscription{Events: sub.events, Kicked: sub.kicked, id: id, owner: h}, nil
			}
		}
	}
	return &Subscription{Events: sub.events, Kicked: sub.kicked, id: id, owner: h}, nil
}
func (h *Hub) Unsubscribe(subscription *Subscription) {
	if subscription == nil || subscription.owner != h {
		return
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	delete(h.subscribers, subscription.id)
}
