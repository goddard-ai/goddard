package runtimeipc

import (
	"context"
	"errors"
	"math"
	"sync"
	"time"
)

// EventSubscription shares one host connection with the other waiters for
// this controller. It only reports readiness; the owner must still read,
// validate, persist, and acknowledge the page under its task lifecycle gate.
type EventSubscription struct {
	owner  *SharedController
	hub    *eventWaitHub
	closed bool // guarded by hub.mu
}

type eventPending struct {
	cursor   EventCursor
	epoch    uint64
	deadline time.Time
	result   chan error
}

type eventWaitHub struct {
	mu      sync.Mutex
	stream  *Client
	ctx     context.Context
	cancel  context.CancelFunc
	wake    chan struct{}
	members map[*EventSubscription]struct{}
	pending map[*EventSubscription]*eventPending
	err     error
}

// OpenEventSubscription retains a shared readiness connection until the last
// task closes its subscription. It does not acquire another controller epoch.
func (c *SharedController) OpenEventSubscription(ctx context.Context) (*EventSubscription, error) {
	c.eventMu.Lock()
	defer c.eventMu.Unlock()
	hub := c.eventHub
	if hub == nil {
		stream, err := c.OpenStream(ctx)
		if err != nil {
			return nil, err
		}
		life, cancel := context.WithCancel(context.Background())
		hub = &eventWaitHub{stream: stream, ctx: life, cancel: cancel, wake: make(chan struct{}, 1), members: make(map[*EventSubscription]struct{}), pending: make(map[*EventSubscription]*eventPending)}
		c.eventHub = hub
		go hub.run()
	}
	hub.mu.Lock()
	defer hub.mu.Unlock()
	if hub.err != nil {
		return nil, hub.err
	}
	subscription := &EventSubscription{owner: c, hub: hub}
	hub.members[subscription] = struct{}{}
	return subscription, nil
}

func (h *eventWaitHub) signal() {
	select {
	case h.wake <- struct{}{}:
	default:
	}
}

// Wait observes a cursor without consuming or acknowledging its events.
func (s *EventSubscription) Wait(ctx context.Context, epoch uint64, cursor EventCursor) error {
	_, err := s.WaitOrWake(ctx, epoch, cursor, nil)
	return err
}

// WaitOrWake also returns when local work is signalled. It removes only this
// subscription's pending cursor; the shared host stream remains usable. A true
// result means the local signal fired, not that a host event was consumed.
func (s *EventSubscription) WaitOrWake(ctx context.Context, epoch uint64, cursor EventCursor, wake <-chan struct{}) (bool, error) {
	if err := ctx.Err(); err != nil {
		return false, err
	}
	h := s.hub
	h.mu.Lock()
	if s.closed {
		h.mu.Unlock()
		return false, errors.New("runtime event subscription is closed")
	}
	if h.err != nil {
		err := h.err
		h.mu.Unlock()
		return false, err
	}
	if h.pending[s] != nil {
		h.mu.Unlock()
		return false, errors.New("runtime event subscription is already waiting")
	}
	pending := &eventPending{cursor: cursor, epoch: epoch, deadline: time.Now().Add(30 * time.Second), result: make(chan error, 1)}
	h.pending[s] = pending
	h.mu.Unlock()
	h.signal()
	select {
	case err := <-pending.result:
		return false, err
	case <-wake:
		h.mu.Lock()
		if h.pending[s] != pending {
			h.mu.Unlock()
			return false, <-pending.result
		}
		delete(h.pending, s)
		h.mu.Unlock()
		h.signal()
		return true, nil
	case <-ctx.Done():
		h.mu.Lock()
		if h.pending[s] == pending {
			delete(h.pending, s)
		}
		h.mu.Unlock()
		h.signal()
		return false, ctx.Err()
	}
}

func (s *EventSubscription) Close() error {
	c, h := s.owner, s.hub
	c.eventMu.Lock()
	defer c.eventMu.Unlock()
	h.mu.Lock()
	if s.closed {
		h.mu.Unlock()
		return nil
	}
	s.closed = true
	delete(h.members, s)
	if pending := h.pending[s]; pending != nil {
		delete(h.pending, s)
		pending.result <- errors.New("runtime event subscription is closed")
	}
	empty := len(h.members) == 0
	h.mu.Unlock()
	if empty {
		if c.eventHub == h {
			c.eventHub = nil
		}
		h.cancel()
	} else {
		h.signal()
	}
	return nil
}

// The wire protocol waits on one session at a time. Rotate a short long-poll
// across subscriptions and scan the other cursors without waiting. This
// bounds connection use and avoids letting one idle session starve another.
func (h *eventWaitHub) run() {
	defer h.stream.Close()
	next := 0
	for {
		h.mu.Lock()
		items := make([]struct {
			sub     *EventSubscription
			pending *eventPending
		}, 0, len(h.pending))
		for sub, pending := range h.pending {
			items = append(items, struct {
				sub     *EventSubscription
				pending *eventPending
			}{sub, pending})
		}
		h.mu.Unlock()
		if len(items) == 0 {
			select {
			case <-h.ctx.Done():
				return
			case <-h.wake:
			}
			continue
		}
		start := next % len(items)
		next++
		for i := range items {
			item := items[(start+i)%len(items)]
			h.mu.Lock()
			current := h.pending[item.sub] == item.pending
			h.mu.Unlock()
			if !current {
				continue
			}
			wait := uint64(0)
			if i == 0 {
				wait = 50
			}
			page, err := h.stream.Events(h.ctx, item.pending.epoch, item.pending.cursor, wait)
			if h.ctx.Err() != nil {
				return
			}
			if err != nil {
				var decision *HostError
				if !errors.As(err, &decision) {
					h.fail(err)
					return
				}
			}
			cursor := item.pending.cursor.Applied
			ready := err != nil || len(page.Events) != 0 || page.HighWater != cursor || (cursor < math.MaxUint64 && page.RetainedFloor > cursor+1) || !time.Now().Before(item.pending.deadline)
			if ready {
				h.mu.Lock()
				if h.pending[item.sub] == item.pending {
					delete(h.pending, item.sub)
					item.pending.result <- err
				}
				h.mu.Unlock()
			}
		}
	}
}

func (h *eventWaitHub) fail(err error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	h.err = err
	for sub, pending := range h.pending {
		delete(h.pending, sub)
		pending.result <- err
	}
}
