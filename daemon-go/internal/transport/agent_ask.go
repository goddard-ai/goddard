package transport

import (
	"encoding/json"
	"errors"
	"strings"
)

// parkedAgentAsk is owned by one active runtime. Its buffered result is sent
// exactly once while holding the hub lock; the waiter never holds that lock.
type parkedAgentAsk struct {
	runtime, requestID string
	result             chan json.RawMessage
	completion         <-chan error
	resolving          bool
	delivered          bool
}

// AgentAskReplyClaim reserves one durable answer without holding the hub lock.
type AgentAskReplyClaim struct {
	session, runtime string
	ask              *parkedAgentAsk
}

// ClaimAgentAskReply identifies a live card. For a durable card it reserves
// the answer until CompleteAgentAskReply or runtime retirement.
func (h *Hub) ClaimAgentAskReply(session, runtime, id string) (*AgentAskReplyClaim, bool, bool) {
	h.mu.Lock()
	defer h.mu.Unlock()
	ask := h.agentAsks[session]
	if ask == nil || ask.runtime != runtime || ask.requestID != id || h.active[session] != runtime || ask.resolving {
		return nil, false, false
	}
	if ask.completion == nil {
		return nil, false, true
	}
	ask.resolving = true
	return &AgentAskReplyClaim{session: session, runtime: runtime, ask: ask}, true, true
}

// CompleteAgentAskReply delivers a durably recorded answer if its exact card
// still owns the slot. Persistence errors leave the reservation fenced.
func (h *Hub) CompleteAgentAskReply(claim *AgentAskReplyClaim, outcome json.RawMessage) (bool, <-chan error) {
	if claim == nil || !json.Valid(outcome) {
		return false, nil
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	ask := claim.ask
	if h.agentAsks[claim.session] != ask || h.active[claim.session] != claim.runtime || !ask.resolving || ask.delivered {
		return false, nil
	}
	return true, h.deliverDurableAgentAskLocked(claim.session, claim.runtime, ask, outcome)
}

// AbortAgentAskReply releases a claim only before any persistence attempt.
func (h *Hub) AbortAgentAskReply(claim *AgentAskReplyClaim) {
	if claim == nil {
		return
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	if h.agentAsks[claim.session] == claim.ask && !claim.ask.delivered {
		claim.ask.resolving = false
	}
}

// CancelClaimedAgentAsk releases a waiter if its context ends while an answer
// intent is still being written. Receipt reconciliation decides the outcome.
func (h *Hub) CancelClaimedAgentAsk(session, runtime, id string) bool {
	h.mu.Lock()
	defer h.mu.Unlock()
	ask := h.agentAsks[session]
	if ask == nil || ask.runtime != runtime || ask.requestID != id || !ask.resolving || ask.delivered {
		return false
	}
	delete(h.agentAsks, session)
	ask.result <- json.RawMessage(`{"type":"cancelled"}`)
	return true
}

func (h *Hub) deliverDurableAgentAskLocked(session, runtime string, ask *parkedAgentAsk, outcome json.RawMessage) <-chan error {
	ask.delivered = true
	ask.result <- append(json.RawMessage(nil), outcome...)
	reply := make(chan error, 1)
	go func() {
		err := <-ask.completion
		h.mu.Lock()
		if err == nil && h.agentAsks[session] == ask && h.active[session] == runtime {
			delete(h.agentAsks, session)
			payload, _ := json.Marshal(map[string]string{"requestId": ask.requestID})
			h.emitLocked(session, runtime, DriverEvent{Kind: "requestSettled", Payload: payload}, true)
		}
		h.mu.Unlock()
		reply <- err
	}()
	return reply
}

// A non-zero-sized token distinguishes runtime incarnations even when a
// runtime UUID and its event sequence are reused.
type agentTurnEpoch struct{ marker byte }

type AgentTurnStamp struct {
	epoch    *agentTurnEpoch
	sequence uint64
}

// AgentTurnObservation captures a hub cursor before host reconciliation. The
// cursor prevents a delayed host observation from overwriting newer events.
func (h *Hub) AgentTurnObservation(session, runtime string) (bool, AgentTurnStamp, bool) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if runtime == "" || h.active[session] != runtime {
		return false, AgentTurnStamp{}, false
	}
	return h.working[session], AgentTurnStamp{epoch: h.workingEpoch[session], sequence: h.sequences[eventKey{session, runtime}]}, true
}

// ParkAgentAsk publishes a daemon-owned question only while its runtime has an
// observed working turn. Turn events and replacement share this lock, so a
// question cannot be parked behind the turn which would have cancelled it.
func (h *Hub) ParkAgentAsk(session, runtime, requestID string, questions json.RawMessage) (<-chan json.RawMessage, error) {
	return h.parkAgentAsk(session, runtime, requestID, questions, nil, nil)
}

// ParkVerifiedAgentAsk applies host evidence and parks the question in one
// hub critical section, provided no event or runtime replacement overtook it.
func (h *Hub) ParkVerifiedAgentAsk(session, runtime, requestID string, questions json.RawMessage, stamp AgentTurnStamp) (<-chan json.RawMessage, error) {
	return h.parkAgentAsk(session, runtime, requestID, questions, &stamp, nil)
}

// ParkDurableAgentAsk adds a completion signal for the desktop response.
func (h *Hub) ParkDurableAgentAsk(session, runtime, requestID string, questions json.RawMessage, stamp AgentTurnStamp, completion <-chan error) (<-chan json.RawMessage, error) {
	if completion == nil {
		return nil, errors.New("agent question completion is unavailable")
	}
	return h.parkAgentAsk(session, runtime, requestID, questions, &stamp, completion)
}

// ResumeAnsweredAgentAsk delivers a saved answer without reopening its card.
// The settlement event is emitted only after the answer receipt commits.
func (h *Hub) ResumeAnsweredAgentAsk(session, runtime, requestID string, outcome json.RawMessage, stamp AgentTurnStamp, completion <-chan error) (<-chan json.RawMessage, error) {
	if !strings.HasPrefix(requestID, "agent-ask-") || !json.Valid(outcome) || completion == nil {
		return nil, errors.New("invalid recovered agent question")
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	if runtime == "" || h.active[session] != runtime || stamp.epoch == nil || h.workingEpoch[session] != stamp.epoch || h.sequences[eventKey{session, runtime}] != stamp.sequence {
		return nil, errors.New("agent question turn observation is stale")
	}
	if h.agentAsks[session] != nil {
		return nil, errors.New("an agent question is already waiting")
	}
	h.working[session] = true
	ask := &parkedAgentAsk{runtime: runtime, requestID: requestID, result: make(chan json.RawMessage, 1), completion: completion, resolving: true}
	h.agentAsks[session] = ask
	h.deliverDurableAgentAskLocked(session, runtime, ask, outcome)
	return ask.result, nil
}

func (h *Hub) parkAgentAsk(session, runtime, requestID string, questions json.RawMessage, stamp *AgentTurnStamp, completion <-chan error) (<-chan json.RawMessage, error) {
	if !strings.HasPrefix(requestID, "agent-ask-") || !json.Valid(questions) {
		return nil, errors.New("invalid agent question")
	}
	payload, err := json.Marshal(map[string]any{"requestId": requestID, "questions": questions})
	if err != nil {
		return nil, err
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	if h.active[session] != runtime || runtime == "" {
		return nil, errors.New("agent question runtime was replaced")
	}
	if stamp != nil && (stamp.epoch == nil || h.workingEpoch[session] != stamp.epoch || h.sequences[eventKey{session, runtime}] != stamp.sequence) {
		return nil, errors.New("agent question turn observation is stale")
	}
	if stamp == nil && !h.working[session] {
		return nil, errors.New("agent question requires a working turn")
	}
	if h.agentAsks[session] != nil {
		return nil, errors.New("an agent question is already waiting")
	}
	if stamp != nil {
		h.working[session] = true
	}
	ask := &parkedAgentAsk{runtime: runtime, requestID: requestID, result: make(chan json.RawMessage, 1), completion: completion}
	h.agentAsks[session] = ask
	h.emitLocked(session, runtime, DriverEvent{Kind: "userInputRequested", Payload: payload}, true)
	return ask.result, nil
}

// ResolveAgentAsk consumes only the exact current card, emits settlement to
// every subscriber, and returns false for a stale or provider-owned request.
func (h *Hub) ResolveAgentAsk(session, runtime, requestID string, outcome json.RawMessage) bool {
	resolved, _ := h.ResolveAgentAskForReply(session, runtime, requestID, outcome)
	return resolved
}

// ResolveAgentAskForReply returns a completion signal without waiting under
// the hub lock. A nil signal denotes a non-durable socket question.
func (h *Hub) ResolveAgentAskForReply(session, runtime, requestID string, outcome json.RawMessage) (bool, <-chan error) {
	if !json.Valid(outcome) {
		return false, nil
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	ask := h.agentAsks[session]
	if ask == nil || ask.runtime != runtime || ask.requestID != requestID || h.active[session] != runtime || ask.resolving {
		return false, nil
	}
	if ask.completion != nil {
		ask.resolving = true
		return true, h.deliverDurableAgentAskLocked(session, runtime, ask, outcome)
	}
	delete(h.agentAsks, session)
	payload, _ := json.Marshal(map[string]string{"requestId": requestID})
	h.emitLocked(session, runtime, DriverEvent{Kind: "requestSettled", Payload: payload}, true)
	ask.result <- append(json.RawMessage(nil), outcome...)
	return true, ask.completion
}

func (h *Hub) cancelAgentAskLocked(session string) {
	if ask := h.agentAsks[session]; ask != nil {
		delete(h.agentAsks, session)
		if !ask.delivered {
			ask.result <- json.RawMessage(`{"type":"cancelled"}`)
		}
	}
}
