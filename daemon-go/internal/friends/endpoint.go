package friends

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"io"
	"os/exec"
	"sync"
	"time"
)

type event struct {
	Ticket string
	Size   uint64
	Done   uint64
	Op     string
	ID     uint64
	Peer   string
	Port   uint16
	Body   json.RawMessage
	Error  string
}

// One child owns the authenticated QUIC endpoint. Only the child's remote_id
// supplies a caller's identity. The body is never trusted for authorization.
type endpoint struct {
	ctx   context.Context
	stop  context.CancelFunc
	done  chan struct{}
	ready chan event
	send  chan []byte
	mu    sync.Mutex
	next  uint64
	calls map[uint64]pendingCall
	port  uint16
}

var errDisconnected = errors.New("friend transport closed")

func startEndpoint(ctx context.Context, binary, dir, peer string, local bool, network *Network) (*endpoint, error) {
	child, cancel := context.WithCancel(ctx)
	args := []string{dir}
	if local {
		args = append(args, "--loopback")
	}
	cmd := exec.CommandContext(child, binary, args...)
	cmd.Env = []string{"LANG=C"}
	stdin, err := cmd.StdinPipe()
	if err != nil {
		cancel()
		return nil, err
	}
	cmd.Cancel = func() error { return stdin.Close() }
	cmd.WaitDelay = 5 * time.Second
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		cancel()
		stdin.Close()
		return nil, err
	}
	if err = cmd.Start(); err != nil {
		cancel()
		return nil, err
	}
	ep := &endpoint{ctx: child, stop: cancel, done: make(chan struct{}), ready: make(chan event, 1), send: make(chan []byte, 32), calls: make(map[uint64]pendingCall)}
	var handlers sync.WaitGroup
	go ep.write(stdin)
	go func() {
		defer close(ep.done)
		ep.read(stdout, network, &handlers)
		cancel()
		network.closeWatches(ep)
		_ = cmd.Wait()
		handlers.Wait()
	}()
	select {
	case msg := <-ep.ready:
		if msg.Peer != peer || local && msg.Port == 0 {
			cancel()
			return nil, errors.New("unexpected friend endpoint identity")
		}
		ep.port = msg.Port
		return ep, nil
	case <-child.Done():
		return nil, errDisconnected
	case <-time.After(15 * time.Second):
		cancel()
		return nil, errors.New("friend transport startup timed out")
	}
}

func (e *endpoint) write(w io.WriteCloser) {
	defer w.Close()
	for {
		select {
		case <-e.ctx.Done():
			return
		case line := <-e.send:
			if _, err := w.Write(line); err != nil {
				e.stop()
				return
			}
		}
	}
}

func (e *endpoint) read(r io.Reader, network *Network, handlers *sync.WaitGroup) {
	scan := bufio.NewScanner(r)
	scan.Buffer(nil, (256<<20)+4096)
	feeds := map[uint64]context.CancelFunc{}
	for scan.Scan() {
		var msg event
		if json.Unmarshal(scan.Bytes(), &msg) != nil {
			return
		}
		switch msg.Op {
		case "ready":
			e.ready <- msg
		case "feed":
			ctx, cancel := context.WithCancel(e.ctx)
			feeds[msg.ID] = cancel
			handlers.Add(1)
			go func() { defer handlers.Done(); defer cancel(); network.serveFeed(ctx, e, msg) }()
		case "feedClosed":
			if cancel := feeds[msg.ID]; cancel != nil {
				cancel()
				delete(feeds, msg.ID)
			}
		case "snapshot", "denied", "sessionEvent", "revoked", "watchClosed":
			network.watchFrame(e, msg)
		case "request":
			handlers.Add(1)
			go func() {
				defer handlers.Done()
				body := network.receive(e.ctx, msg)
				_ = e.post(e.ctx, row{"op": "reply", "id": msg.ID, "body": body})
			}()
		case "progress":
			e.mu.Lock()
			progress := e.calls[msg.ID].progress
			e.mu.Unlock()
			select {
			case progress <- msg.Done:
			default:
			}
		case "result":
			e.mu.Lock()
			ch := e.calls[msg.ID].reply
			delete(e.calls, msg.ID)
			e.mu.Unlock()
			if ch != nil {
				ch <- msg
			}
		default:
			return
		}
	}
}

func (e *endpoint) post(ctx context.Context, value row) error {
	data, err := json.Marshal(value)
	if err != nil {
		return err
	}
	select {
	case e.send <- append(data, '\n'):
		return nil
	case <-ctx.Done():
		return ctx.Err()
	case <-e.ctx.Done():
		return errDisconnected
	}
}

func (e *endpoint) call(ctx context.Context, value row) (event, error) {
	return e.callProgress(ctx, value, nil)
}

type pendingCall struct {
	reply    chan event
	progress chan uint64
}

func (e *endpoint) callProgress(ctx context.Context, value row, update func(uint64)) (event, error) {
	ch := make(chan event, 1)
	var progress chan uint64
	if update != nil {
		progress = make(chan uint64, 1)
	}
	e.mu.Lock()
	e.next++
	id := e.next
	e.calls[id] = pendingCall{ch, progress}
	e.mu.Unlock()
	defer func() { e.mu.Lock(); delete(e.calls, id); e.mu.Unlock() }()
	value["id"] = id
	if err := e.post(ctx, value); err != nil {
		return event{}, err
	}
	for {
		select {
		case done := <-progress:
			update(done)
		case response := <-ch:
			if response.Error != "" {
				return event{}, errors.New(response.Error)
			}
			return response, nil
		case <-ctx.Done():
			return event{}, ctx.Err()
		case <-e.ctx.Done():
			return event{}, errDisconnected
		}
	}
}
