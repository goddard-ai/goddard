package transport

import (
	"container/list"
	"context"
	"encoding/json"
	"errors"
	"sync"
)

// Request contains a decoded wire request. Command must be validated by the
// backend against its full command schema before it performs side effects.
type Request struct {
	RequestID string
	SessionID string
	RuntimeID string
	Command   json.RawMessage
	// StableIngress is set only by the host-owned ingress adapter, never by
	// decoding a client request. Long-lived commands may need special routing.
	StableIngress   bool
	DeferredIngress bool
}

// RequestBackend validates and executes commands and returns a serialized
// ResponseOutcome. The agent argument is empty for ordinary clients.
type RequestBackend interface {
	Handle(context.Context, Request, string) (json.RawMessage, error)
}

// Dispatcher implements shared execution policy; worker admission, ordering,
// cancellation and socket queues are not implemented here.
type Dispatcher struct {
	Hub                     *Hub
	Cache                   *ResponseCache
	Backend                 RequestBackend
	ManagesTerminalStart    bool
	agentAskMu              sync.Mutex
	agentAskPending         map[string]*pendingAgentAskDispatch
	agentAskCompleted       map[string]*list.Element
	agentAskCompletionOrder list.List
	agentAskCompletionBytes int
}
type DispatchResult struct {
	Outcome  json.RawMessage
	Respond  bool
	Executed bool
	Failed   bool
}

func cachedDispatch(raw json.RawMessage) DispatchResult {
	var envelope struct{ Status string }
	_ = json.Unmarshal(raw, &envelope)
	return DispatchResult{Outcome: raw, Respond: true, Failed: envelope.Status == "error"}
}

func isAgentCommand(kind string) bool {
	switch kind {
	case "boss", "agentCreateSession", "agentPrompt", "agentWireframe", "wireframeComments", "agentRenameSelf", "agentScratch", "agentProposeArchive", "agentMergeSubmit", "agentReadSession", "agentSearchSessions", "agentHistorySearch", "agentProjectMap", "agentAsk", "agentResources", "agentListModels", "agentComputerUse", "agentComputerUseRun", "agentComputerUseReset", "upsertCustomCommand", "removeCustomCommand", "listCustomCommands":
		return true
	default:
		return false
	}
}

// taskCatalogChanged mirrors the Rust server's changed-command list.
func taskCatalogChanged(kind string, command map[string]json.RawMessage) bool {
	switch kind {
	case "applySidebarIntent", "updateTaskMetadata", "switchSessionProvider", "removeSession", "forkSessionFromResponse", "rewindSessionToMessage", "agentCreateSession", "agentPrompt", "agentRenameSelf", "agentProposeArchive", "cancelQueuedPrompt", "setDesktopQueuedPrompt", "setFriendNickname":
		return true
	case "boss":
		var operation struct {
			Type string `json:"type"`
		}
		if json.Unmarshal(command["operation"], &operation) != nil {
			return false
		}
		switch operation.Type {
		case "open", "counsel", "clear", "automation", "summon", "createPlan", "finalizePlan", "control", "reportBlocker", "eval", "rename":
			return true
		}
	}
	return false
}

// Dispatch checks agent scope before the response cache. In-flight agent
// questions share their result; other concurrent duplicates may both execute.
func (d *Dispatcher) Dispatch(ctx context.Context, request Request, admission Admission) (result DispatchResult, dispatchErr error) {
	if d.Hub == nil || d.Cache == nil || d.Backend == nil {
		return DispatchResult{}, errors.New("dispatcher is not initialized")
	}
	var command map[string]json.RawMessage
	if json.Unmarshal(request.Command, &command) != nil || command == nil {
		return DispatchResult{}, errors.New("invalid command")
	}
	kind, err := stringField(command, "type")
	if err != nil {
		return DispatchResult{}, err
	}
	notification := request.RequestID == nilRequestID
	if admission.AgentTask != "" && !isAgentCommand(kind) {
		raw := json.RawMessage(`{"status":"error","error":{"message":"an agent credential may only run agent commands"}}`)
		return DispatchResult{Outcome: raw, Respond: !notification, Failed: true}, nil
	}
	exposure := kind == "setDaemonExposure"
	// A request ID may recur after credential rotation. Keep secrets out of
	// the shared replay cache and always read the current value.
	cacheable := !notification && !exposure && kind != "getInferenceCredential"
	if exposure && !admission.Primary {
		raw := json.RawMessage(`{"status":"error","error":{"message":"daemon exposure requires the primary authentication token"}}`)
		return DispatchResult{Outcome: raw, Respond: !notification, Failed: true}, nil
	}
	if kind == "agentAsk" && !notification {
		pending, leader, cached, err := d.beginAgentAskDispatch(request, admission)
		if err != nil {
			return DispatchResult{}, err
		}
		if cached != nil {
			return cachedDispatch(cached), nil
		}
		if !leader {
			select {
			case <-pending.done:
				result := pending.result
				result.Outcome = append(json.RawMessage(nil), result.Outcome...)
				result.Executed = false
				return result, pending.err
			case <-ctx.Done():
				return DispatchResult{}, ctx.Err()
			}
		}
		defer func() { d.finishAgentAskDispatch(request.RequestID, pending, result, dispatchErr) }()
	} else if cacheable {
		if cached, ok := d.Cache.Lookup(request.RequestID); ok {
			return cachedDispatch(cached), nil
		}
	}
	starts := kind == "start" || (!d.ManagesTerminalStart && (kind == "openTerminal" || kind == "openCommandTerminal"))
	if kind == "start" {
		if owner, ok := d.Backend.(interface{ ManagesRuntimeStart() bool }); ok && owner.ManagesRuntimeStart() {
			starts = false
		}
	}
	if starts {
		d.Hub.BeginRuntime(request.SessionID, request.RuntimeID)
	}
	var attention *attentionSnapshot
	switch kind {
	case "respond", "respondUserInput", "clarifyUserInput", "cancelUserInput":
		if id, err := stringField(command, "requestId"); err == nil {
			snapshot := d.Hub.captureAttention(request.SessionID, request.RuntimeID, id)
			attention = &snapshot
		}
	}
	outcome, err := d.Backend.Handle(ctx, request, admission.AgentTask)
	if err != nil {
		outcome, _ = json.Marshal(map[string]any{"status": "error", "error": map[string]string{"message": err.Error()}})
	}
	var envelope struct {
		Status string `json:"status"`
	}
	if err := json.Unmarshal(outcome, &envelope); err != nil || (envelope.Status != "ok" && envelope.Status != "error") {
		if starts {
			d.Hub.EndRuntime(request.SessionID, &request.RuntimeID)
		}
		return DispatchResult{}, errors.New("backend returned an invalid response outcome")
	}
	if cacheable && kind != "agentAsk" {
		if err := d.Cache.Store(request.RequestID, outcome); err != nil {
			if starts {
				d.Hub.EndRuntime(request.SessionID, &request.RuntimeID)
			}
			return DispatchResult{}, err
		}
	}
	if envelope.Status == "ok" {
		d.Hub.reconcileTaskCatalog(kind, command, outcome, SubscriptionFromContext(ctx))
		if taskCatalogChanged(kind, command) {
			d.Hub.BroadcastTaskStateChanged(SubscriptionFromContext(ctx))
		}
		if attention != nil {
			d.Hub.resolveCapturedAttention(*attention)
		}
	} else if starts {
		d.Hub.EndRuntime(request.SessionID, &request.RuntimeID)
	}
	return DispatchResult{Outcome: append(json.RawMessage(nil), outcome...), Respond: !notification, Executed: true, Failed: envelope.Status == "error"}, nil
}
