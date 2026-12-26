package transport

import (
	"context"
	"encoding/json"
	"errors"
	"sync"
)

const runtimeQueueLimit = 256
const runtimeControlReserve = 32
const runtimeMailboxBytes = MaxWireMessageBytes
const runtimeTotalQueuedBytes = 4 * MaxWireMessageBytes

var ErrRuntimeQueueFull = errors.New("The runtime request queue is full. Try again shortly.")

type queuedRuntimeRequest struct {
	ctx       context.Context
	request   Request
	admission Admission
	bytes     int
	result    chan RuntimeResult
	signalled *RuntimeCancellation
	kind      string
}
type runtimeMailbox struct {
	queue       []queuedRuntimeRequest
	queuedBytes int
	active      *RuntimeCancellation
}
type RuntimeResult struct {
	Dispatch DispatchResult
	Err      error
}

// RuntimeQueues serializes accepted work per session while different sessions
// execute independently. Queued ordinary requests share byte limits and a
// control reserve. Lifecycle-aware worker retention and full rejection behavior
// remain to be added before wiring this queue to a live server.
type RuntimeQueues struct {
	mu          sync.Mutex
	dispatcher  *Dispatcher
	mailboxes   map[string]*runtimeMailbox
	queuedBytes int
}

func NewRuntimeQueues(dispatcher *Dispatcher) *RuntimeQueues {
	return &RuntimeQueues{dispatcher: dispatcher, mailboxes: make(map[string]*runtimeMailbox)}
}
func reservedRuntimeControl(kind string) bool {
	switch kind {
	case "cancel", "cancelComputerUse", "closeSession", "closeTerminal", "removeSession":
		return true
	}
	return false
}

// Submit takes ownership of the request and returns a one-result channel.
// Size is the original encoded wire message length, not just the command.
func (q *RuntimeQueues) Submit(ctx context.Context, request Request, admission Admission, encodedBytes int) (<-chan RuntimeResult, error) {
	if q.dispatcher == nil || encodedBytes < 0 {
		return nil, errors.New("invalid runtime queue submission")
	}
	var command map[string]json.RawMessage
	if json.Unmarshal(request.Command, &command) != nil {
		return nil, errors.New("invalid command")
	}
	kind, err := stringField(command, "type")
	if err != nil {
		return nil, err
	}
	reserved := reservedRuntimeControl(kind)
	q.mu.Lock()
	defer q.mu.Unlock()
	mailbox := q.mailboxes[request.SessionID]
	count, localBytes := 0, 0
	if mailbox != nil {
		count = len(mailbox.queue)
		localBytes = mailbox.queuedBytes
	}
	// A duplicate completed Stop or an agent credential may not signal the
	// active driver. Capture the specific operation under the mailbox gate.
	var signalled *RuntimeCancellation
	if kind == "cancel" && admission.AgentTask == "" && mailbox != nil && mailbox.active != nil {
		cached := false
		if request.RequestID != nilRequestID && q.dispatcher.Cache != nil {
			_, cached = q.dispatcher.Cache.Lookup(request.RequestID)
		}
		if !cached && mailbox.active.signal(request.RuntimeID) {
			signalled = mailbox.active
		}
	}
	if reserved {
		if count >= runtimeQueueLimit+runtimeControlReserve {
			return nil, ErrRuntimeQueueFull
		}
	} else if count >= runtimeQueueLimit || encodedBytes > runtimeMailboxBytes-localBytes || encodedBytes > runtimeTotalQueuedBytes-q.queuedBytes {
		return nil, ErrRuntimeQueueFull
	}
	if mailbox == nil {
		mailbox = &runtimeMailbox{}
		q.mailboxes[request.SessionID] = mailbox
		go q.run(request.SessionID, mailbox)
	}
	bytes := encodedBytes
	if reserved {
		bytes = 0
	}
	result := make(chan RuntimeResult, 1)
	request.Command = append(json.RawMessage(nil), request.Command...)
	mailbox.queue = append(mailbox.queue, queuedRuntimeRequest{ctx: ctx, request: request, admission: admission, bytes: bytes, result: result, signalled: signalled, kind: kind})
	mailbox.queuedBytes += bytes
	q.queuedBytes += bytes
	return result, nil
}
func (q *RuntimeQueues) run(session string, mailbox *runtimeMailbox) {
	for {
		q.mu.Lock()
		if len(mailbox.queue) == 0 {
			delete(q.mailboxes, session)
			q.mu.Unlock()
			return
		}
		item := mailbox.queue[0]
		mailbox.queue[0] = queuedRuntimeRequest{}
		mailbox.queue = mailbox.queue[1:]
		mailbox.queuedBytes -= item.bytes
		q.queuedBytes -= item.bytes
		cancellation := &RuntimeCancellation{signalled: item.signalled}
		if item.kind == "applyOptions" || item.kind == "promptWithConfiguration" || item.kind == "rewindSessionToMessage" {
			cancellation.runtime = item.request.RuntimeID
			cancellation.prebind = true
		}
		mailbox.active = cancellation
		q.mu.Unlock()
		ctx := context.WithValue(item.ctx, runtimeCancellationKey{}, cancellation)
		result, err := q.dispatcher.Dispatch(ctx, item.request, item.admission)
		q.mu.Lock()
		mailbox.active = nil
		q.mu.Unlock()
		item.result <- RuntimeResult{Dispatch: result, Err: err}
		close(item.result)
	}
}
