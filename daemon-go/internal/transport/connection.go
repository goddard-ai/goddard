package transport

import (
	"context"
	"encoding/json"
	"sync"
	"time"

	"github.com/gorilla/websocket"
)

// ExperimentalConnection shares independent request budgets and runtime
// mailboxes across all clients of a daemon.
type ExperimentalConnection struct {
	Pools      RequestPools
	Dispatcher *Dispatcher
	Runtime    *RuntimeQueues
	// Shutdown is set only when the daemon has a supervising parent.
	Shutdown context.CancelFunc
	IdleGate *IdleShutdownGate
}

func runtimeCommand(kind string) bool {
	switch kind {
	case "setTaskView", "attachSession", "start", "promptWithConfiguration", "prompt", "steer", "compact", "goal", "cancel", "cancelComputerUse", "refreshBackgroundWork", "stopBackgroundWork", "respond", "respondUserInput", "clarifyUserInput", "cancelUserInput", "runComputerTool", "rejectComputerTool", "applyOptions", "rollback", "fork", "forkSessionFromResponse", "switchSessionProvider", "rewindSessionToMessage", "openTerminal", "openCommandTerminal", "writeTerminal", "resizeTerminal", "closeTerminal", "closeSession", "removeSession":
		return true
	default:
		return false
	}
}

type connectionReply struct {
	Type      string          `json:"type"`
	RequestID string          `json:"requestId"`
	Outcome   json.RawMessage `json:"outcome"`
}

func errorReply(id, message string) connectionReply {
	raw, _ := json.Marshal(map[string]any{"status": "error", "error": map[string]string{"message": message}})
	return connectionReply{Type: "response", RequestID: id, Outcome: raw}
}

// Handle is compatible with Server.Handle. Accepted backend work is detached
// from socket lifetime, but delivery to a disconnected socket is discarded.
func (c *ExperimentalConnection) Handle(ctx context.Context, conn *websocket.Conn, admission Admission) {
	if c.Dispatcher == nil || c.Dispatcher.Hub == nil || c.Runtime == nil {
		return
	}
	owner := &shutdownOwner{c}
	defer c.IdleGate.release(owner, "")
	var sub *Subscription
	if admission.ReceivesEvents() {
		var err error
		sub, err = c.Dispatcher.Hub.Subscribe(admission, "")
		if err != nil {
			return
		}
		defer c.Dispatcher.Hub.Unsubscribe(sub)
	}
	done := make(chan struct{})
	defer close(done)
	replies := make(chan any, 256)
	writerDone := make(chan struct{})
	inflight := make(chan struct{}, 256)
	var events <-chan HubMessage
	var kicked <-chan struct{}
	if sub != nil {
		events = sub.Messages
		kicked = sub.Kicked
	}
	go func() {
		defer close(writerDone)
		defer conn.Close()
		for {
			select {
			case <-done:
				return
			case <-kicked:
				return
			case reply := <-replies:
				if conn.SetWriteDeadline(time.Now().Add(5*time.Second)) != nil {
					return
				}
				if ack, stop := reply.(shutdownAck); stop {
					if conn.WriteJSON(ack.body) == nil && !ack.committed {
						c.Shutdown()
					}
					return
				}
				if conn.WriteJSON(reply) != nil {
					return
				}
			case event := <-events:
				if conn.SetWriteDeadline(time.Now().Add(5*time.Second)) != nil {
					return
				}
				if conn.WriteJSON(event) != nil {
					return
				}
			}
		}
	}()
	deliver := func(reply any) {
		select {
		case replies <- reply:
		case <-writerDone:
		case <-done:
		}
	}
	for {
		kind, payload, err := conn.ReadMessage()
		if err != nil {
			return
		}
		if kind != websocket.TextMessage {
			continue
		}
		request, err := DecodeRequestEnvelope(payload)
		if err != nil {
			if reply, handled := c.shutdownControl(payload, admission, owner); handled {
				if reply != nil {
					deliver(reply)
				}
				if ack, stop := reply.(shutdownAck); stop {
					// The single socket writer must flush the acknowledgement
					// before cancellation closes the listener.
					<-writerDone
					if ack.committed {
						c.Shutdown()
					}
					return
				}
				continue
			}
			if id, ok := RecoverRequestID(payload); ok {
				deliver(errorReply(id, "daemon could not decode request: "+err.Error()))
			}
			continue
		}
		var command struct {
			Type string `json:"type"`
		}
		if json.Unmarshal(request.Command, &command) != nil {
			continue
		}
		select {
		case inflight <- struct{}{}:
		default:
			if request.RequestID != nilRequestID {
				deliver(errorReply(request.RequestID, "daemon request queue is full; retry shortly"))
			}
			continue
		}
		release, err := c.IdleGate.Enter()
		if err != nil {
			<-inflight
			if request.RequestID != nilRequestID {
				deliver(errorReply(request.RequestID, err.Error()))
			}
			continue
		}
		workCtx := withSubscription(context.WithoutCancel(ctx), sub)
		if runtimeCommand(command.Type) {
			result, err := c.Runtime.Submit(workCtx, request, admission, len(payload))
			if err != nil {
				release()
				<-inflight
				if request.RequestID != nilRequestID {
					deliver(errorReply(request.RequestID, err.Error()))
				}
				continue
			}
			go func(id string) {
				defer func() { <-inflight }()
				response := <-result
				release()
				if response.Err != nil {
					if id != nilRequestID {
						deliver(errorReply(id, response.Err.Error()))
					}
					return
				}
				if response.Dispatch.Respond {
					deliver(connectionReply{Type: "response", RequestID: id, Outcome: response.Dispatch.Outcome})
				}
			}(request.RequestID)
		} else {
			name, label := requestClass(command.Type, request.Command, admission.AgentTask != "")
			finish := sync.OnceFunc(func() { release(); <-inflight })
			reject := func(message string) {
				finish()
				if request.RequestID != nilRequestID {
					deliver(errorReply(request.RequestID, message))
				}
			}
			run := func() string {
				response, err := c.Dispatcher.Dispatch(workCtx, request, admission)
				if err != nil {
					reject(err.Error())
					return "error"
				}
				finish()
				if response.Respond {
					deliver(connectionReply{Type: "response", RequestID: request.RequestID, Outcome: response.Outcome})
				}
				if response.Failed {
					return "error"
				}
				return "ok"
			}
			if name == "" {
				// Approvals and checkpoint captures own separate admission.
				go run()
			} else {
				c.Pools.pool(name).submit(&poolJob{timing: requestTiming{Operation: label}, bytes: len(payload), run: run, reject: reject})
			}
		}
	}
}
