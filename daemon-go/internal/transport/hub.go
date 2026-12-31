package transport

import (
	"bytes"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"math"
	"slices"
	"sync"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

const maxReplayEvents = 2048
const maxSubscriberMessages = 16384
const maxHistoricalInvalidationBytes = 64 * 1024
const maxAgentSteerPublications = 8192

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

// HubMessage shares one ordered queue for sequenced events and controls.
type HubMessage struct {
	liveRequest any
	OriginURL   string
	Type        string
	SequencedEvent
	Revoked     bool
	Settings    json.RawMessage
	Automations json.RawMessage
	Pairing     json.RawMessage
	Friends     json.RawMessage
	Revision    uint64
	QueueID     string
}

func (m HubMessage) MarshalJSON() ([]byte, error) {
	switch m.Type {
	case "bossSpeechRequested", "bossBrowseRequested", "wireframePreviewRequested", "wireframeCommentsChanged":
		return json.Marshal(m.liveRequest)
	case "event":
		return json.Marshal(struct {
			Type string `json:"type"`
			SequencedEvent
		}{m.Type, m.SequencedEvent})
	case "taskStateChanged":
		return json.Marshal(struct {
			Type     string `json:"type"`
			Revision uint64 `json:"revision"`
		}{m.Type, m.Revision})
	case "landingQueueChanged":
		return json.Marshal(struct {
			Type     string `json:"type"`
			QueueID  string `json:"queueId"`
			Revision uint64 `json:"revision"`
		}{m.Type, m.QueueID, m.Revision})
	case "replayGap":
		return json.Marshal(struct {
			Type string `json:"type"`
		}{m.Type})
	case "settingsChanged":
		return json.Marshal(struct {
			Type     string          `json:"type"`
			Settings json.RawMessage `json:"settings"`
		}{m.Type, m.Settings})
	case "automationsChanged":
		return json.Marshal(struct {
			Type  string          `json:"type"`
			State json.RawMessage `json:"state"`
		}{m.Type, m.Automations})
	case "pairingChanged":
		return json.Marshal(struct {
			Type  string          `json:"type"`
			State json.RawMessage `json:"state"`
		}{m.Type, m.Pairing})
	case "friendsChanged":
		return json.Marshal(struct {
			Type  string          `json:"type"`
			State json.RawMessage `json:"state"`
		}{m.Type, m.Friends})
	case "reviewChanged":
		return json.Marshal(struct {
			Type   string `json:"type"`
			Origin string `json:"originUrl"`
		}{m.Type, m.OriginURL})
	case "friendSessionClosed":
		return json.Marshal(struct {
			Type      string `json:"type"`
			SessionID string `json:"sessionId"`
			Revoked   bool   `json:"revoked"`
		}{m.Type, m.SessionID, m.Revoked})
	default:
		return nil, errors.New("unknown hub message")
	}
}

type replayJournal struct {
	events                    []SequencedEvent
	start                     int
	evictedSequence           uint64
	evictedHistoricalSequence uint64
	unreplayedSequence        uint64
}

type eventKey struct{ session, runtime string }
type agentSteerPublication struct {
	kind   string
	digest [sha256.Size]byte
}
type Subscription struct {
	Messages <-chan HubMessage
	Kicked   <-chan struct{}
	id       uint64
	owner    *Hub
}
type hubSubscriber struct {
	messages                         chan HubMessage
	kicked                           chan struct{}
	filter                           string
	views                            map[string]TaskViewInterest
	historicalTranscriptInvalidation bool
}

// Hub owns replay journals and bounded live-event subscriptions.
type Hub struct {
	mu                sync.Mutex
	epoch             string
	nextID            uint64
	taskStateRevision uint64
	catalogProjects   map[string]catalogProject
	catalogSessions   map[string]catalogSession
	active            map[string]string
	working           map[string]bool
	workingEpoch      map[string]*agentTurnEpoch
	agentAsks         map[string]*parkedAgentAsk
	agentPermissions  map[string]*parkedAgentPermission
	sequences         map[eventKey]uint64
	journals          map[eventKey]*replayJournal
	agentSteers       map[eventKey]map[string]agentSteerPublication
	subscribers       map[uint64]*hubSubscriber
	bossPrompters     map[string]uint64
	terminalOwners    map[string]uint64
	attention         map[string]*taskAttention
	taskOutput        map[string]*taskOutput
	external          map[string]bool
	externalEpoch     map[string]string
	externalUncertain map[string]bool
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
	return &Hub{epoch: epoch, catalogProjects: make(map[string]catalogProject), catalogSessions: make(map[string]catalogSession), active: make(map[string]string), working: make(map[string]bool), workingEpoch: make(map[string]*agentTurnEpoch), agentAsks: make(map[string]*parkedAgentAsk), sequences: make(map[eventKey]uint64), journals: make(map[eventKey]*replayJournal), agentSteers: make(map[eventKey]map[string]agentSteerPublication), subscribers: make(map[uint64]*hubSubscriber), bossPrompters: make(map[string]uint64), terminalOwners: make(map[string]uint64), attention: make(map[string]*taskAttention), taskOutput: make(map[string]*taskOutput), external: make(map[string]bool), externalEpoch: make(map[string]string), externalUncertain: make(map[string]bool)}, nil
}

func (h *Hub) BeginRuntime(session, runtime string) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if previous, ok := h.active[session]; ok {
		if previous == runtime && !h.external[session] {
			return
		}
		if previous != runtime {
			h.emitLocked(session, previous, DriverEvent{Kind: "processExited", Payload: json.RawMessage("null")}, false)
		}
	}
	delete(h.bossPrompters, session)
	h.active[session] = runtime
	delete(h.external, session)
	delete(h.externalEpoch, session)
	delete(h.externalUncertain, session)
	h.clearSession(session)
	h.workingEpoch[session] = &agentTurnEpoch{}
}

// BroadcastTaskStateChanged advances the process-local catalog revision and
// notifies normal subscribers other than the originating connection.
func (h *Hub) BroadcastTaskStateChanged(source *Subscription) {
	h.mu.Lock()
	defer h.mu.Unlock()
	h.broadcastTaskStateChangedLocked(source)
}

func (h *Hub) broadcastTaskStateChangedLocked(source *Subscription) {
	if h.taskStateRevision < math.MaxUint64 {
		h.taskStateRevision++
	}
	for id, sub := range h.subscribers {
		if sub.filter != "" || (source != nil && source.owner == h && source.id == id) {
			continue
		}
		select {
		case sub.messages <- HubMessage{Type: "taskStateChanged", Revision: h.taskStateRevision}:
		default:
			h.removeSubscriber(id)
			close(sub.kicked)
		}
	}
}

// SendLandingQueueChanged invalidates a landing queue for one subscribed client.
func (h *Hub) SendLandingQueueChanged(source *Subscription, queue string, revision uint64) bool {
	if source == nil || source.owner != h {
		return false
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	sub := h.subscribers[source.id]
	if sub == nil || sub.filter != "" {
		return false
	}
	select {
	case sub.messages <- HubMessage{Type: "landingQueueChanged", QueueID: queue, Revision: revision}:
		return true
	default:
		h.removeSubscriber(source.id)
		close(sub.kicked)
		return false
	}
}

// BroadcastSettingsChanged sends a validated settings snapshot to all normal
// subscribers except the source. Session-filtered friend feeds receive events
// only, and a full queue kicks its subscriber just like other hub messages.
func (h *Hub) BroadcastSettingsChanged(settings json.RawMessage, source *Subscription) error {
	settings = bytes.TrimSpace(settings)
	if !json.Valid(settings) || len(settings) == 0 || settings[0] != '{' {
		return errors.New("invalid settings snapshot")
	}
	payload := append(json.RawMessage(nil), settings...)
	h.mu.Lock()
	defer h.mu.Unlock()
	for id, sub := range h.subscribers {
		if sub.filter != "" || (source != nil && source.owner == h && source.id == id) {
			continue
		}
		select {
		case sub.messages <- HubMessage{Type: "settingsChanged", Settings: append(json.RawMessage(nil), payload...)}:
		default:
			h.removeSubscriber(id)
			close(sub.kicked)
		}
	}
	return nil
}

// BroadcastAutomationsChanged sends a committed document to desktop feeds.
func (h *Hub) BroadcastAutomationsChanged(state json.RawMessage) {
	payload := append(json.RawMessage(nil), state...)
	h.mu.Lock()
	defer h.mu.Unlock()
	for id, sub := range h.subscribers {
		if sub.filter != "" {
			continue
		}
		select {
		case sub.messages <- HubMessage{Type: "automationsChanged", Automations: payload}:
		default:
			h.removeSubscriber(id)
			close(sub.kicked)
		}
	}
}

// BroadcastPairingChanged sends a credential-free pairing snapshot to desktop feeds.
func (h *Hub) BroadcastPairingChanged(state json.RawMessage) {
	h.broadcastDesktop(HubMessage{Type: "pairingChanged", Pairing: slices.Clone(state)})
}

func (h *Hub) BroadcastReviewChanged(origin string) {
	h.broadcastDesktop(HubMessage{Type: "reviewChanged", OriginURL: origin})
}

func (h *Hub) BroadcastFriendsChanged(state json.RawMessage) {
	h.broadcastDesktop(HubMessage{Type: "friendsChanged", Friends: slices.Clone(state)})
}

func (h *Hub) BroadcastBossSpeech(request string, parts []string, source *Subscription) int {
	const kind = "bossSpeechRequested"
	return h.sendDesktop(HubMessage{Type: kind, liveRequest: map[string]any{"type": kind, "requestId": request, "parts": slices.Clone(parts)}}, source)
}

func (h *Hub) BroadcastBossBrowse(request, session, url string, title *string) {
	const kind = "bossBrowseRequested"
	h.broadcastDesktop(HubMessage{Type: kind, liveRequest: map[string]any{"type": kind, "requestId": request, "sessionId": session, "url": url, "title": title}})
}

func (h *Hub) broadcastDesktop(message HubMessage) { h.sendDesktop(message, nil) }

func (h *Hub) sendDesktop(message HubMessage, source *Subscription) int {
	delivered := 0
	h.mu.Lock()
	defer h.mu.Unlock()
	for id, sub := range h.subscribers {
		if sub.filter != "" || (source != nil && source.owner == h && source.id == id) {
			continue
		}
		select {
		case sub.messages <- message:
			delivered++
		default:
			h.removeSubscriber(id)
			close(sub.kicked)
		}
	}
	return delivered
}

// FriendSessionClosed retires the borrowed runtime and broadcasts its reason
// on the same ordered queue as events. Session-filtered friend feeds receive
// only events, matching Rust's subscription filter.
func (h *Hub) FriendSessionClosed(session string, revoked bool) {
	h.mu.Lock()
	defer h.mu.Unlock()
	h.endRuntimeLocked(session, nil)
	for id, sub := range h.subscribers {
		if sub.filter != "" {
			continue
		}
		select {
		case sub.messages <- HubMessage{Type: "friendSessionClosed", SequencedEvent: SequencedEvent{SessionID: session}, Revoked: revoked}:
		default:
			h.removeSubscriber(id)
			close(sub.kicked)
		}
	}
}
func (h *Hub) EndRuntime(session string, runtime *string) {
	h.mu.Lock()
	defer h.mu.Unlock()
	h.endRuntimeLocked(session, runtime)
}

// The caller holds h.mu so retirement and its associated control can share
// the same order as newly arriving external events.
func (h *Hub) endRuntimeLocked(session string, runtime *string) {
	if runtime != nil {
		active, ok := h.active[session]
		if !ok || active != *runtime {
			return
		}
	}
	delete(h.bossPrompters, session)
	delete(h.active, session)
	delete(h.external, session)
	delete(h.externalEpoch, session)
	delete(h.externalUncertain, session)
	for _, sub := range h.subscribers {
		delete(sub.views, session)
	}
	h.clearSession(session)
}
func (h *Hub) clearSession(session string) {
	h.cancelAgentAskLocked(session)
	h.cancelAgentPermissionLocked(session)
	delete(h.working, session)
	delete(h.workingEpoch, session)
	delete(h.attention, session)
	delete(h.taskOutput, session)
	h.clearJournals(session)
}
func (h *Hub) clearJournals(session string) {
	for key := range h.agentSteers {
		if key.session == session {
			delete(h.agentSteers, key)
		}
	}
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

// EmitAgentSteerOnce deduplicates a replayable result within the current
// runtime. Reuse with a changed payload or a retired runtime is refused.
func (h *Hub) EmitAgentSteerOnce(session, runtime, delivery, kind string, payload json.RawMessage) bool {
	id, err := wireuuid.Normalize(delivery)
	if err != nil || id != delivery || id == "00000000-0000-0000-0000-000000000000" || (kind != "steerAccepted" && kind != "steerRejected") || !json.Valid(payload) {
		return false
	}
	publication := agentSteerPublication{kind: kind, digest: sha256.Sum256(payload)}
	if !h.mu.TryLock() {
		return false
	}
	defer h.mu.Unlock()
	if h.active[session] != runtime || runtime == "" || h.external[session] {
		return false
	}
	key := eventKey{session, runtime}
	publications := h.agentSteers[key]
	if prior, ok := publications[delivery]; ok {
		return prior == publication
	}
	if len(publications) >= maxAgentSteerPublications {
		return false
	}
	if publications == nil {
		publications = make(map[string]agentSteerPublication)
		h.agentSteers[key] = publications
	}
	publications[delivery] = publication
	h.emitLocked(session, runtime, DriverEvent{Kind: kind, Payload: payload}, true)
	return true
}

// ForgetAgentSteer releases process-local deduplication only after the caller
// durably records the host acknowledgment. Future retries must consult that
// durable record before publishing again.
func (h *Hub) ForgetAgentSteer(session, runtime, delivery string) {
	h.mu.Lock()
	defer h.mu.Unlock()
	key := eventKey{session, runtime}
	if h.active[session] == runtime {
		delete(h.agentSteers[key], delivery)
		if len(h.agentSteers[key]) == 0 {
			delete(h.agentSteers, key)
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
	switch event.Kind {
	case "turnStarted":
		h.working[session] = true
	case "turnParked":
		h.working[session] = false
	case "turnFinished", "processExited":
		delete(h.working, session)
		h.cancelAgentAskLocked(session)
		if event.Kind == "processExited" {
			h.cancelAgentPermissionLocked(session)
		}
	}
	attention := h.attention[session]
	if attention == nil {
		attention = &taskAttention{}
		h.attention[session] = attention
	}
	attention.apply(event)
	if event.Kind == "backgroundWork" {
		output := h.taskOutput[session]
		if output == nil {
			output = &taskOutput{}
			h.taskOutput[session] = output
		}
		output.apply(event)
	}
	key := eventKey{session, runtime}
	item := h.sequenceEvent(key, event)
	if event.Kind == "historicalTranscriptSnapshot" {
		// Retain only a bounded marker. A capable reconnecting client must
		// invalidate its window; an old client gets its normal view handoff.
		marker := item
		marker.Event.Payload = json.RawMessage("null")
		h.appendJournal(key, marker)
	} else if replayable {
		stored := item
		stored.Event.Payload = withoutSnapshot(item.Event.Payload)
		if !bytes.Equal(stored.Event.Payload, item.Event.Payload) {
			h.recordUnreplayed(key, item.Sequence)
		}
		h.appendJournal(key, stored)
	} else {
		h.recordUnreplayed(key, item.Sequence)
	}
	if owner, ok := h.terminalOwners[session]; ok {
		h.deliver(owner, item)
	} else {
		h.broadcast(item, h.external[session])
	}
}

func (h *Hub) appendJournal(key eventKey, event SequencedEvent) {
	journal := h.journalFor(key)
	if len(journal.events) < maxReplayEvents {
		journal.events = append(journal.events, event)
	} else {
		evicted := journal.events[journal.start]
		if evicted.Sequence > journal.evictedSequence {
			journal.evictedSequence = evicted.Sequence
		}
		if evicted.Event.Kind == "historicalTranscriptSnapshot" && evicted.Sequence > journal.evictedHistoricalSequence {
			journal.evictedHistoricalSequence = evicted.Sequence
		}
		journal.events[journal.start] = event
		journal.start = (journal.start + 1) % maxReplayEvents
	}
}

func (h *Hub) journalFor(key eventKey) *replayJournal {
	journal := h.journals[key]
	if journal == nil {
		journal = &replayJournal{}
		h.journals[key] = journal
	}
	return journal
}

// Targeted events also advance the runtime sequence. Recording them globally
// may require other subscribers to resynchronize, but a reconnect cannot
// otherwise establish whether its own one-shot state was delivered.
func (h *Hub) recordUnreplayed(key eventKey, sequence uint64) {
	journal := h.journalFor(key)
	if sequence > journal.unreplayedSequence {
		journal.unreplayedSequence = sequence
	}
}

// EmitExternal retains the sharer's epoch and sequence and applies its replay
// classification.
func (h *Hub) EmitExternal(item SequencedEvent) {
	h.mu.Lock()
	defer h.mu.Unlock()
	changed := h.external[item.SessionID] && (h.active[item.SessionID] != item.RuntimeID || h.externalEpoch[item.SessionID] != item.Epoch)
	if active, ok := h.active[item.SessionID]; !ok || active != item.RuntimeID || !h.external[item.SessionID] || h.externalEpoch[item.SessionID] != item.Epoch {
		h.active[item.SessionID] = item.RuntimeID
		h.clearJournals(item.SessionID)
		delete(h.externalUncertain, item.SessionID)
	}
	h.external[item.SessionID] = true
	h.externalEpoch[item.SessionID] = item.Epoch
	key := eventKey{item.SessionID, item.RuntimeID}
	previous := h.sequences[key]
	if item.Sequence < previous {
		// A regressing peer sequence cannot establish a trustworthy replay
		// boundary, even if the cursor happens to match the old high water.
		h.externalUncertain[item.SessionID] = true
		changed = true
	} else if item.Sequence > previous {
		if item.Sequence-previous > 1 {
			h.recordUnreplayed(key, item.Sequence-1)
			changed = true
		}
		h.sequences[key] = item.Sequence
	}
	if changed {
		// A relay can itself miss upstream events. Fence current capable
		// clients before the later event can advance their applied cursors.
		for id, sub := range h.subscribers {
			if !sub.historicalTranscriptInvalidation || (sub.filter != "" && sub.filter != item.SessionID) {
				continue
			}
			select {
			case sub.messages <- HubMessage{Type: "replayGap"}:
			default:
				h.removeSubscriber(id)
				close(sub.kicked)
			}
		}
	}
	item.Event.Payload = append(json.RawMessage(nil), item.Event.Payload...)
	if item.Event.Kind == "historicalTranscriptSnapshot" {
		marker := item
		marker.Event.Payload = json.RawMessage("null")
		h.appendJournal(key, marker)
	} else if externalReplayable(item.Event) {
		h.appendJournal(key, item)
	} else {
		h.recordUnreplayed(key, item.Sequence)
	}
	h.broadcast(item, true)
}
func (h *Hub) broadcast(item SequencedEvent, external bool) {
	for id, sub := range h.subscribers {
		if !sub.accepts(item) && !(external && sub.filter == "") {
			continue
		}
		if item.Event.Kind == "historicalTranscriptSnapshot" && sub.views != nil {
			if view, ok := sub.views[item.SessionID]; !ok || !view.Detail {
				continue
			}
		}
		if !external {
			h.deliver(id, sub.projectBroadcast(item))
			continue
		}
		view, hasView := sub.views[item.SessionID]
		projected := item
		if !hasView || sub.views == nil || view.Detail {
			projected.Event.Payload = withoutSnapshot(item.Event.Payload)
		}
		h.deliverUnchecked(id, projected)
	}
}
func externalReplayable(event DriverEvent) bool {
	switch event.Kind {
	case "textDelta", "reasoningDelta", "terminalOutput", "terminalExited", "terminalError", "sandboxSetup", "historicalTranscriptSnapshot":
		return false
	case "backgroundWork":
		var payload struct {
			Type string `json:"type"`
		}
		_ = json.Unmarshal(event.Payload, &payload)
		return payload.Type != "outputDelta"
	default:
		return true
	}
}

// sequenceEvent must be called with the hub lock held.
func (h *Hub) sequenceEvent(key eventKey, event DriverEvent) SequencedEvent {
	sequence := h.sequences[key]
	if sequence < math.MaxUint64 {
		sequence++
	}
	h.sequences[key] = sequence
	event.Payload = append(json.RawMessage(nil), event.Payload...)
	return SequencedEvent{SessionID: key.session, RuntimeID: key.runtime, Epoch: h.epoch, Sequence: sequence, Event: event}
}

func (h *Hub) removeSubscriber(id uint64) {
	delete(h.subscribers, id)
	for session, owner := range h.terminalOwners {
		if owner == id {
			delete(h.terminalOwners, session)
		}
	}
}

func (h *Hub) deliver(id uint64, item SequencedEvent) {
	sub, ok := h.subscribers[id]
	if !ok || !sub.accepts(item) {
		return
	}
	h.deliverUnchecked(id, item)
}
func (h *Hub) deliverUnchecked(id uint64, item SequencedEvent) {
	sub, ok := h.subscribers[id]
	if !ok {
		return
	}
	if item.Event.Kind == "historicalTranscriptSnapshot" {
		if sub.historicalTranscriptInvalidation {
			type update struct {
				MessageID string `json:"messageId"`
				TurnID    string `json:"turnId"`
				Inserted  bool   `json:"inserted"`
			}
			var payload struct {
				Updates []struct {
					MessageID string `json:"messageId"`
					TurnID    string `json:"turnId"`
					Inserted  *bool  `json:"inserted"`
				} `json:"historicalUpdates"`
				Revision *uint64 `json:"transcriptRevision"`
			}
			updates := json.RawMessage("null")
			if json.Unmarshal(item.Event.Payload, &payload) == nil && payload.Revision != nil && len(payload.Updates) > 0 {
				normalized := make([]update, 0, len(payload.Updates))
				for _, entry := range payload.Updates {
					message, messageErr := wireuuid.Normalize(entry.MessageID)
					turn, turnErr := wireuuid.Normalize(entry.TurnID)
					if messageErr != nil || turnErr != nil || entry.Inserted == nil {
						normalized = nil
						break
					}
					normalized = append(normalized, update{message, turn, *entry.Inserted})
				}
				if len(normalized) > 0 {
					encoded, _ := json.Marshal(struct {
						Revision uint64   `json:"revision"`
						Updates  []update `json:"updates"`
					}{*payload.Revision, normalized})
					if len(encoded) <= maxHistoricalInvalidationBytes {
						updates = encoded
					}
				}
			}
			item.Event = DriverEvent{Kind: "transcriptInvalidated", Payload: updates}
		} else {
			item.Event.Kind = "taskViewSnapshot"
		}
	}
	select {
	case sub.messages <- HubMessage{Type: "event", SequencedEvent: item}:
	default:
		h.removeSubscriber(id)
		close(sub.kicked)
	}
}

// EmitTo delivers a live-only event to one connection, consuming a sequence
// without adding it to the replay journal. False lets the caller fall back.
func (h *Hub) EmitTo(session, runtime string, event DriverEvent, target *Subscription) bool {
	if target == nil || target.owner != h {
		return false
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	return h.emitToLocked(session, runtime, event, target)
}

// emitToLocked sends one targeted live-only event while holding h.mu.
func (h *Hub) emitToLocked(session, runtime string, event DriverEvent, target *Subscription) bool {
	if target == nil || target.owner != h {
		return false
	}
	if active, ok := h.active[session]; !ok || active != runtime {
		return false
	}
	sub, ok := h.subscribers[target.id]
	if !ok || !sub.accepts(SequencedEvent{SessionID: session, Event: event}) {
		return false
	}
	key := eventKey{session, runtime}
	item := h.sequenceEvent(key, event)
	h.recordUnreplayed(key, item.Sequence)
	h.deliver(target.id, item)
	_, delivered := h.subscribers[target.id]
	return delivered
}

// ClaimTerminal routes the session's live events to the claiming subscriber.
// The retained PTY tail is sent only to that subscriber and never journaled.
func (h *Hub) ClaimTerminal(session, runtime string, target *Subscription, tail []byte) bool {
	if target == nil || target.owner != h {
		return false
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	if _, ok := h.subscribers[target.id]; !ok {
		return false
	}
	h.terminalOwners[session] = target.id
	if len(tail) > 0 {
		payload, _ := json.Marshal(struct {
			Data string `json:"data"`
		}{base64.StdEncoding.EncodeToString(tail)})
		key := eventKey{session, runtime}
		item := h.sequenceEvent(key, DriverEvent{Kind: "terminalOutput", Payload: payload})
		h.recordUnreplayed(key, item.Sequence)
		h.deliver(target.id, item)
	}
	return true
}

func (h *Hub) ReleaseTerminal(session string) {
	h.mu.Lock()
	defer h.mu.Unlock()
	delete(h.terminalOwners, session)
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

func replaySequence(cursors []ReplayCursor, key eventKey, epoch string) uint64 {
	for _, cursor := range cursors {
		if cursor.SessionID == key.session && cursor.RuntimeID == key.runtime && cursor.Epoch == epoch {
			return cursor.Sequence
		}
	}
	return 0
}

func (h *Hub) streamEpoch(session string) string {
	if h.external[session] {
		return h.externalEpoch[session]
	}
	return h.epoch
}

// Called under h.mu before replay. Capable subscribers must resynchronize all
// resident task views if a cursor is missing or lost authority, a journal
// rolled over, or replay exceeds their queue.
func (h *Hub) replayNeedsResync(cursors []ReplayCursor, filter string) bool {
	known := make(map[eventKey]struct{}, len(cursors))
	for _, cursor := range cursors {
		if filter != "" && filter != cursor.SessionID {
			continue
		}
		if active, ok := h.active[cursor.SessionID]; cursor.Epoch != h.streamEpoch(cursor.SessionID) || !ok || active != cursor.RuntimeID || h.externalUncertain[cursor.SessionID] {
			return true
		}
		key := eventKey{cursor.SessionID, cursor.RuntimeID}
		if cursor.Sequence > h.sequences[key] {
			return true
		}
		known[key] = struct{}{}
	}
	if len(known) == 0 {
		return true
	}
	for session, runtime := range h.active {
		if filter != "" && filter != session {
			continue
		}
		if _, ok := known[eventKey{session, runtime}]; !ok {
			return true
		}
	}
	count := 0
	for key, journal := range h.journals {
		if filter != "" && filter != key.session {
			continue
		}
		sequence := replaySequence(cursors, key, h.streamEpoch(key.session))
		if journal.evictedSequence > sequence || journal.unreplayedSequence > sequence {
			return true
		}
		for i := 0; i < len(journal.events); i++ {
			if journal.events[(journal.start+i)%len(journal.events)].Sequence > sequence {
				count++
			}
			if count > maxSubscriberMessages {
				return true
			}
		}
	}
	return count > maxSubscriberMessages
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
	sub := &hubSubscriber{messages: make(chan HubMessage, maxSubscriberMessages), kicked: make(chan struct{}), filter: filter, historicalTranscriptInvalidation: admission.HistoricalTranscriptInvalidation}
	h.subscribers[id] = sub
	if sub.historicalTranscriptInvalidation && h.replayNeedsResync(admission.ResumeFrom, filter) {
		// This unsequenced control comes before every replayed event. The
		// subscriber must obtain ordered task-view snapshots, including
		// attention and control state, before trusting its resident views.
		sub.messages <- HubMessage{Type: "replayGap"}
	}
	for key, journal := range h.journals {
		if filter != "" && filter != key.session {
			continue
		}
		sequence := replaySequence(admission.ResumeFrom, key, h.streamEpoch(key.session))
		if sub.historicalTranscriptInvalidation && journal.evictedHistoricalSequence > sequence {
			// An evicted historical change must still precede all retained
			// replay events. Its payload is intentionally never retained.
			marker := SequencedEvent{SessionID: key.session, RuntimeID: key.runtime, Epoch: h.streamEpoch(key.session), Sequence: journal.evictedHistoricalSequence, Event: DriverEvent{Kind: "transcriptInvalidated", Payload: json.RawMessage("null")}}
			select {
			case sub.messages <- HubMessage{Type: "event", SequencedEvent: marker}:
			default:
				return &Subscription{Messages: sub.messages, Kicked: sub.kicked, id: id, owner: h}, nil
			}
		}
		for i := 0; i < len(journal.events); i++ {
			event := journal.events[(journal.start+i)%len(journal.events)]
			if event.Sequence <= sequence {
				continue
			}
			if event.Event.Kind == "historicalTranscriptSnapshot" {
				if !sub.historicalTranscriptInvalidation {
					continue
				}
				event.Event = DriverEvent{Kind: "transcriptInvalidated", Payload: json.RawMessage("null")}
			}
			select {
			case sub.messages <- HubMessage{Type: "event", SequencedEvent: event}:
			default:
				return &Subscription{Messages: sub.messages, Kicked: sub.kicked, id: id, owner: h}, nil
			}
		}
	}
	return &Subscription{Messages: sub.messages, Kicked: sub.kicked, id: id, owner: h}, nil
}
func (h *Hub) Unsubscribe(subscription *Subscription) {
	if subscription == nil || subscription.owner != h {
		return
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	h.removeSubscriber(subscription.id)
}

// TerminalOwnedBy reports whether a reconnecting subscriber already owns the PTY stream.
func (h *Hub) TerminalOwnedBy(session string, target *Subscription) bool {
	if target == nil || target.owner != h {
		return false
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	owner, ok := h.terminalOwners[session]
	return ok && owner == target.id
}

// EmitTerminal only delivers to the current owner. A disconnected PTY keeps
// running, but its output must never fall back to the general event stream.
func (h *Hub) EmitTerminal(session, runtime string, event DriverEvent) {
	h.mu.Lock()
	defer h.mu.Unlock()
	owner, claimed := h.terminalOwners[session]
	if active, ok := h.active[session]; !claimed || !ok || active != runtime {
		return
	}
	key := eventKey{session, runtime}
	item := h.sequenceEvent(key, event)
	h.recordUnreplayed(key, item.Sequence)
	h.deliver(owner, item)
}

func (h *Hub) BroadcastWireframePreview(session, path string) {
	const kind = "wireframePreviewRequested"
	h.broadcastDesktop(HubMessage{Type: kind, liveRequest: map[string]string{"type": kind, "sessionId": session, "path": path}})
}
func (h *Hub) BroadcastWireframeComments(session, document string) {
	const kind = "wireframeCommentsChanged"
	h.broadcastDesktop(HubMessage{Type: kind, liveRequest: map[string]string{"type": kind, "sessionId": session, "document": document}})
}

// EmitBossPrompt remembers only the connection ID, never its message queue.
func (h *Hub) EmitBossPrompt(session, runtime string, event DriverEvent, source *Subscription) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if source != nil && source.owner == h && h.active[session] == runtime {
		h.bossPrompters[session] = source.id
	}
	h.emitLocked(session, runtime, event, true)
}

// RequestBossTerminal resolves the current runtime and delivers the intent
// under one lock so a replacement runtime cannot receive a stale request.
func (h *Hub) RequestBossTerminal(session string, payload json.RawMessage, source *Subscription, fromAgent bool) bool {
	h.mu.Lock()
	defer h.mu.Unlock()
	runtime, ok := h.active[session]
	if !ok {
		return false
	}
	if fromAgent {
		source = nil
		if id, found := h.bossPrompters[session]; found {
			source = &Subscription{owner: h, id: id}
		}
	}
	event := DriverEvent{Kind: "bossTerminalIntent", Payload: payload}
	if !h.emitToLocked(session, runtime, event, source) {
		// As in the Rust event sink, only the broadcast fallback is replayable.
		h.emitLocked(session, runtime, event, true)
	}
	return true
}
