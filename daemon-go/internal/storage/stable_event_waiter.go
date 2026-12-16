package storage

import (
	"context"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

type stableStreamOpener interface {
	OpenStream(context.Context) (*runtimeipc.Client, error)
}

// StableEventWaiter uses a separate controller stream so waiting for provider
// events does not hold the task lifecycle gate or block commands.
type StableEventWaiter struct {
	owner  *ManagedStableAttachment
	stream *runtimeipc.Client
	life   context.Context
	cancel context.CancelFunc
}

func (a *ManagedStableAttachment) OpenEventWaiter(ctx context.Context) (*StableEventWaiter, error) {
	a.mu.Lock()
	if a.closed || a.manager == nil || a.attachment == nil {
		a.mu.Unlock()
		return nil, errors.New("stable runtime attachment is closed")
	}
	opener, ok := a.owner.(stableStreamOpener)
	a.mu.Unlock()
	if !ok {
		return nil, errors.New("stable runtime cannot open event waiter")
	}
	stream, err := opener.OpenStream(ctx)
	if err != nil {
		return nil, err
	}
	life, cancel := context.WithCancel(context.Background())
	waiter := &StableEventWaiter{owner: a, stream: stream, life: life, cancel: cancel}
	a.mu.Lock()
	if a.closed {
		a.mu.Unlock()
		cancel()
		_ = stream.Close()
		return nil, errors.New("stable runtime attachment is closed")
	}
	if a.waiters == nil {
		a.waiters = make(map[*StableEventWaiter]struct{})
	}
	a.waiters[waiter] = struct{}{}
	a.mu.Unlock()
	return waiter, nil
}

// Wait waits for availability, without applying or acknowledging the page.
// A subsequent gated poll validates and commits the current cursor's page.
func (w *StableEventWaiter) Wait(ctx context.Context) error {
	a := w.owner
	a.mu.Lock()
	if a.closed {
		a.mu.Unlock()
		return errors.New("stable runtime attachment is closed")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		a.mu.Unlock()
		return errors.New("stable runtime attachment was replaced")
	}
	attachment := a.attachment
	attachment.mu.Lock()
	if attachment.stopped {
		attachment.mu.Unlock()
		a.mu.Unlock()
		return errors.New("stable runtime attachment is stopped")
	}
	cursor := runtimeipc.EventCursor{SessionID: attachment.row.RuntimeSessionID, Generation: attachment.row.Generation, Applied: attachment.row.AppliedSeq}
	epoch := attachment.epoch
	attachment.mu.Unlock()
	a.mu.Unlock()
	waitCtx, cancel := context.WithCancel(ctx)
	stop := context.AfterFunc(w.life, cancel)
	defer func() { stop(); cancel() }()
	_, err := w.stream.Events(waitCtx, epoch, cursor, 30000)
	if err != nil && w.life.Err() != nil && ctx.Err() == nil {
		return errors.New("stable runtime attachment is closed")
	}
	return err
}
func (w *StableEventWaiter) Close() error {
	w.cancel()
	w.owner.mu.Lock()
	delete(w.owner.waiters, w)
	w.owner.mu.Unlock()
	return w.stream.Close()
}
