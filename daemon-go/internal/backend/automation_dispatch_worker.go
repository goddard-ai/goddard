package backend

import (
	"context"
	"errors"
	"sync"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

type automationDispatchWorker struct {
	ctx    context.Context
	slots  chan struct{}
	mu     sync.Mutex
	closed bool
	active sync.WaitGroup
	report func(error)
}

// StartDispatchWorker installs the daemon-owned lifetime for asynchronous
// manual and webhook dispatch. Stop waits for all accepted workers.
func (b *AutomationReads) StartDispatchWorker(parent context.Context, report func(error)) func() {
	ctx, cancel := context.WithCancel(parent)
	worker := &automationDispatchWorker{ctx: ctx, slots: make(chan struct{}, 8), report: report}
	b.worker = worker
	return func() {
		worker.mu.Lock()
		worker.closed = true
		cancel()
		worker.mu.Unlock()
		worker.active.Wait()
	}
}

func (b AutomationReads) enqueueRun(ctx context.Context, id, trigger, webhookKey string) (storage.StoredAutomationRun, error) {
	var empty storage.StoredAutomationRun
	w := b.worker
	if w == nil || b.Dispatch == nil {
		return empty, errors.New("automation dispatch is unavailable")
	}
	if err := ctx.Err(); err != nil {
		return empty, err
	}
	w.mu.Lock()
	if w.closed || w.ctx.Err() != nil {
		w.mu.Unlock()
		return empty, errors.New("automation dispatch is shutting down")
	}
	select {
	case w.slots <- struct{}{}:
		w.active.Add(1)
	default:
		w.mu.Unlock()
		return empty, errors.New("automation dispatch is busy")
	}
	w.mu.Unlock()
	release := func() {
		<-w.slots
		w.active.Done()
	}
	leave, err := b.IdleGate.Enter()
	if err != nil {
		release()
		return empty, err
	}
	run, err := b.acceptRun(id, time.Now(), trigger, webhookKey)
	if err != nil || run.Status != "pending" {
		leave()
		release()
		return run.StoredAutomationRun, err
	}
	go func() {
		defer release()
		defer leave()
		if err := b.dispatchRun(w.ctx, run); err != nil && w.report != nil {
			w.report(err)
		}
	}()
	return run.StoredAutomationRun, nil
}
