package transport

import (
	"bytes"
	"container/list"
	"encoding/json"
	"errors"
)

// Long-lived questions need a shared result while a person is answering.
// Other commands retain the Rust daemon's completed-response cache semantics.
const maxPendingAgentAskDispatches = 256
const maxPendingAgentAskBytes = 4 * MaxWireMessageBytes

type pendingAgentAskDispatch struct {
	session, runtime, agent string
	primary                 bool
	command                 json.RawMessage
	done                    chan struct{}
	result                  DispatchResult
	err                     error
}

type completedAgentAskDispatch struct {
	id      string
	pending *pendingAgentAskDispatch
	bytes   int
}

func (p *pendingAgentAskDispatch) matches(request Request, admission Admission) bool {
	return p.session == request.SessionID && p.runtime == request.RuntimeID && p.agent == admission.AgentTask && p.primary == admission.Primary && bytes.Equal(p.command, request.Command)
}

func (d *Dispatcher) beginAgentAskDispatch(request Request, admission Admission) (*pendingAgentAskDispatch, bool, json.RawMessage, error) {
	d.agentAskMu.Lock()
	defer d.agentAskMu.Unlock()
	if pending := d.agentAskPending[request.RequestID]; pending != nil {
		if !pending.matches(request, admission) {
			return nil, false, nil, errors.New("agent question request ID is already in use")
		}
		return pending, false, nil, nil
	}
	// Answers must never enter the global ID-only response cache: another agent
	// could reuse an ID and receive the first agent's answer. Keep the original
	// request identity alongside each completed answer under this same gate.
	if entry := d.agentAskCompleted[request.RequestID]; entry != nil {
		completed := entry.Value.(completedAgentAskDispatch)
		if !completed.pending.matches(request, admission) {
			return nil, false, nil, errors.New("agent question request ID is already in use")
		}
		return nil, false, append(json.RawMessage(nil), completed.pending.result.Outcome...), nil
	}
	bytesPending := len(request.Command)
	for _, pending := range d.agentAskPending {
		bytesPending += len(pending.command)
	}
	if len(d.agentAskPending) >= maxPendingAgentAskDispatches || bytesPending > maxPendingAgentAskBytes {
		return nil, false, nil, errors.New("too many pending agent questions")
	}
	if d.agentAskPending == nil {
		d.agentAskPending = make(map[string]*pendingAgentAskDispatch)
	}
	pending := &pendingAgentAskDispatch{session: request.SessionID, runtime: request.RuntimeID, agent: admission.AgentTask, primary: admission.Primary, command: append(json.RawMessage(nil), request.Command...), done: make(chan struct{})}
	d.agentAskPending[request.RequestID] = pending
	return pending, true, nil, nil
}

func (d *Dispatcher) finishAgentAskDispatch(id string, pending *pendingAgentAskDispatch, result DispatchResult, err error) {
	d.agentAskMu.Lock()
	defer d.agentAskMu.Unlock()
	pending.result = result
	pending.result.Outcome = append(json.RawMessage(nil), result.Outcome...)
	pending.err = err
	if err == nil && result.Respond {
		size := len(id) + len(pending.session) + len(pending.runtime) + len(pending.agent) + len(pending.command) + len(pending.result.Outcome)
		for d.agentAskCompletionOrder.Len() > 0 && (d.agentAskCompletionOrder.Len() >= maxCachedResponses || d.agentAskCompletionBytes+size > maxCachedResponseBytes) {
			oldest := d.agentAskCompletionOrder.Front()
			entry := oldest.Value.(completedAgentAskDispatch)
			delete(d.agentAskCompleted, entry.id)
			d.agentAskCompletionBytes -= entry.bytes
			d.agentAskCompletionOrder.Remove(oldest)
		}
		if size <= maxCachedResponseBytes {
			if d.agentAskCompleted == nil {
				d.agentAskCompleted = make(map[string]*list.Element)
			}
			entry := completedAgentAskDispatch{id: id, pending: pending, bytes: size}
			d.agentAskCompleted[id] = d.agentAskCompletionOrder.PushBack(entry)
			d.agentAskCompletionBytes += size
		}
	}
	delete(d.agentAskPending, id)
	close(pending.done)
}
