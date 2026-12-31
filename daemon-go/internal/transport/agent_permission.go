package transport

import (
	"encoding/json"
	"errors"
	"strings"
)

const ComputerApprovalPrefix = "goddard-computer-use:"

// Daemon-owned permission cards outlive a turn, but belong to one runtime.
type parkedAgentPermission struct {
	runtime, id string
	result      chan *string
	durable     bool
	resolving   bool
}

func (h *Hub) ParkAgentPermission(session, runtime, id string, payload json.RawMessage) (<-chan *string, error) {
	return h.parkAgentPermission(session, runtime, id, payload, false)
}

// ParkDurableAgentPermission requires an answer intent before delivery.
func (h *Hub) ParkDurableAgentPermission(session, runtime, id string, payload json.RawMessage) (<-chan *string, error) {
	return h.parkAgentPermission(session, runtime, id, payload, true)
}

func (h *Hub) parkAgentPermission(session, runtime, id string, payload json.RawMessage, durable bool) (<-chan *string, error) {
	var fields struct {
		RequestID string `json:"requestId"`
	}
	allowed := strings.HasPrefix(id, "agent-rename-") || !durable && (strings.HasPrefix(id, "agent-archive-") || strings.HasPrefix(id, ComputerApprovalPrefix))
	if !allowed || json.Unmarshal(payload, &fields) != nil || fields.RequestID != id {
		return nil, errors.New("invalid agent permission")
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	if runtime == "" || h.active[session] != runtime {
		return nil, errors.New("agent permission runtime was replaced")
	}
	if h.agentPermissions[session] != nil {
		return nil, errors.New("task already has a request waiting on the user")
	}
	if h.agentPermissions == nil {
		h.agentPermissions = make(map[string]*parkedAgentPermission)
	}
	card := &parkedAgentPermission{runtime: runtime, id: id, result: make(chan *string, 1), durable: durable}
	h.agentPermissions[session] = card
	h.emitLocked(session, runtime, DriverEvent{Kind: "permission", Payload: payload}, true)
	return card.result, nil
}

type AgentPermissionReplyClaim struct {
	session, runtime string
	card             *parkedAgentPermission
}

// ClaimAgentPermissionReply reserves the exact live card while its intent is saved.
func (h *Hub) ClaimAgentPermissionReply(session, runtime, id string) (*AgentPermissionReplyClaim, bool, bool) {
	h.mu.Lock()
	defer h.mu.Unlock()
	card := h.agentPermissions[session]
	if card == nil || card.runtime != runtime || card.id != id || h.active[session] != runtime || card.resolving {
		return nil, false, false
	}
	if !card.durable {
		return nil, false, true
	}
	card.resolving = true
	return &AgentPermissionReplyClaim{session: session, runtime: runtime, card: card}, true, true
}

// AbortAgentPermissionReply is safe only before attempting persistence.
func (h *Hub) AbortAgentPermissionReply(claim *AgentPermissionReplyClaim) {
	if claim == nil {
		return
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	if h.agentPermissions[claim.session] == claim.card {
		claim.card.resolving = false
	}
}

func (h *Hub) CompleteAgentPermissionReply(claim *AgentPermissionReplyClaim, option string) bool {
	if claim == nil {
		return false
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	card := claim.card
	if h.agentPermissions[claim.session] != card || h.active[claim.session] != claim.runtime || !card.resolving {
		return false
	}
	delete(h.agentPermissions, claim.session)
	payload, _ := json.Marshal(map[string]string{"requestId": card.id})
	h.emitLocked(claim.session, claim.runtime, DriverEvent{Kind: "requestSettled", Payload: payload}, true)
	card.result <- &option
	return true
}

// ResolveAgentPermission consumes only the exact live card, at most once.
func (h *Hub) ResolveAgentPermission(session, runtime, id, option string) bool {
	h.mu.Lock()
	defer h.mu.Unlock()
	card := h.agentPermissions[session]
	if card == nil || card.runtime != runtime || card.id != id || h.active[session] != runtime || card.durable || card.resolving {
		return false
	}
	delete(h.agentPermissions, session)
	payload, _ := json.Marshal(map[string]string{"requestId": id})
	h.emitLocked(session, runtime, DriverEvent{Kind: "requestSettled", Payload: payload}, true)
	card.result <- &option
	return true
}

// CancelAgentPermission withdraws an exact card when its caller goes away.
func (h *Hub) CancelAgentPermission(session, runtime, id string) {
	h.mu.Lock()
	defer h.mu.Unlock()
	card := h.agentPermissions[session]
	if card == nil || card.runtime != runtime || card.id != id {
		return
	}
	delete(h.agentPermissions, session)
	payload, _ := json.Marshal(map[string]string{"requestId": id})
	h.emitLocked(session, runtime, DriverEvent{Kind: "requestSettled", Payload: payload}, true)
	card.result <- nil
}

func (h *Hub) cancelAgentPermissionLocked(session string) {
	if card := h.agentPermissions[session]; card != nil {
		delete(h.agentPermissions, session)
		if h.active[session] == card.runtime {
			payload, _ := json.Marshal(map[string]string{"requestId": card.id})
			h.emitLocked(session, card.runtime, DriverEvent{Kind: "requestSettled", Payload: payload}, true)
		}
		card.result <- nil
	}
}
