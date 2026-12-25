package runtimeipc

import (
	"context"
	"errors"
	"testing"
	"time"
)

func TestEventSubscriptionWakePreservesHostReadiness(t *testing.T) {
	h := &eventWaitHub{wake: make(chan struct{}, 1), pending: make(map[*EventSubscription]*eventPending)}
	subscription := &EventSubscription{hub: h}
	wake := make(chan struct{}, 1)
	type result struct {
		woke bool
		err  error
	}
	start := func(ctx context.Context) <-chan result {
		t.Helper()
		out := make(chan result, 1)
		go func() {
			woke, err := subscription.WaitOrWake(ctx, 7, EventCursor{SessionID: "task", Generation: 1}, wake)
			out <- result{woke, err}
		}()
		select {
		case <-h.wake:
		case <-time.After(3 * time.Second):
			t.Fatal("subscription did not start")
		}
		return out
	}
	first := start(context.Background())
	wake <- struct{}{}
	if got := <-first; !got.woke || got.err != nil {
		t.Fatalf("local wake: %+v", got)
	}
	h.mu.Lock()
	if len(h.pending) != 0 {
		h.mu.Unlock()
		t.Fatal("local wake left a pending host cursor")
	}
	h.mu.Unlock()
	// Consume the hub's update signal from removing the first pending wait.
	<-h.wake
	second := start(context.Background())
	hostErr := errors.New("host reports stale cursor")
	h.mu.Lock()
	pending := h.pending[subscription]
	delete(h.pending, subscription)
	pending.result <- hostErr
	wake <- struct{}{}
	h.mu.Unlock()
	if got := <-second; got.woke || !errors.Is(got.err, hostErr) {
		t.Fatalf("simultaneous wake lost host result: %+v", got)
	}
	select {
	case <-wake:
	default:
	}
	ctx, cancel := context.WithCancel(context.Background())
	third := start(ctx)
	cancel()
	if got := <-third; got.woke || !errors.Is(got.err, context.Canceled) {
		t.Fatalf("cancelled wait: %+v", got)
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	if len(h.pending) != 0 {
		t.Fatal("cancelled wait left a pending host cursor")
	}
}
