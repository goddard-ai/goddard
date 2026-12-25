package storage

import (
	"context"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
)

type stableStreamOpener interface {
	OpenStream(context.Context) (*runtimeipc.Client, error)
}

// StableEventWaiter waits without holding the task lifecycle gate or blocking
// commands. Managed tasks on one host share a readiness connection.
type StableEventWaiter struct {
	owner        *ManagedStableAttachment
	stream       *runtimeipc.Client
	subscription *runtimeipc.EventSubscription
	life         context.Context
	cancel       context.CancelFunc
}

// CanWake reports whether a local signal can interrupt the wait without
// disrupting its host stream.
func (w *StableEventWaiter) CanWake() bool { return w != nil && w.subscription != nil }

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
	var stream *runtimeipc.Client
	var subscription *runtimeipc.EventSubscription
	var err error
	if controller, ok := a.owner.(*runtimeipc.SharedController); ok {
		subscription, err = controller.OpenEventSubscription(ctx)
	} else {
		stream, err = opener.OpenStream(ctx)
	}
	if err != nil {
		return nil, err
	}
	life, cancel := context.WithCancel(context.Background())
	waiter := &StableEventWaiter{owner: a, stream: stream, subscription: subscription, life: life, cancel: cancel}
	a.mu.Lock()
	if a.closed {
		a.mu.Unlock()
		cancel()
		if subscription != nil {
			_ = subscription.Close()
		} else {
			_ = stream.Close()
		}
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
	_, err := w.waitOrWake(ctx, nil)
	return err
}

// WaitOrWake returns on host readiness or local work without consuming host
// events. Local wakeups require a shared subscription: cancelling a legacy
// dedicated stream can discard an in-flight response and poison that stream.
func (w *StableEventWaiter) WaitOrWake(ctx context.Context, wake <-chan struct{}) (bool, error) {
	if wake == nil || w.subscription == nil {
		return false, errors.New("runtime event wakeup is unavailable")
	}
	return w.waitOrWake(ctx, wake)
}

func (w *StableEventWaiter) waitOrWake(ctx context.Context, wake <-chan struct{}) (bool, error) {
	a := w.owner
	a.mu.Lock()
	if a.closed {
		a.mu.Unlock()
		return false, errors.New("stable runtime attachment is closed")
	}
	a.manager.mu.Lock()
	current := a.manager.attachments[a.taskID] == a
	a.manager.mu.Unlock()
	if !current {
		a.mu.Unlock()
		return false, errors.New("stable runtime attachment was replaced")
	}
	attachment := a.attachment
	attachment.mu.Lock()
	if attachment.stopped {
		attachment.mu.Unlock()
		a.mu.Unlock()
		return false, errors.New("stable runtime attachment is stopped")
	}
	cursor := runtimeipc.EventCursor{SessionID: attachment.row.RuntimeSessionID, Generation: attachment.row.Generation, Applied: attachment.row.AppliedSeq}
	epoch := attachment.epoch
	attachment.mu.Unlock()
	a.mu.Unlock()
	waitCtx, cancel := context.WithCancel(ctx)
	stop := context.AfterFunc(w.life, cancel)
	defer func() { stop(); cancel() }()
	var err error
	var woke bool
	if w.subscription != nil {
		woke, err = w.subscription.WaitOrWake(waitCtx, epoch, cursor, wake)
	} else {
		_, err = w.stream.Events(waitCtx, epoch, cursor, 30000)
	}
	if err != nil && w.life.Err() != nil && ctx.Err() == nil {
		return false, errors.New("stable runtime attachment is closed")
	}
	return woke, err
}
func (w *StableEventWaiter) Close() error {
	w.cancel()
	w.owner.mu.Lock()
	delete(w.owner.waiters, w)
	w.owner.mu.Unlock()
	if w.subscription != nil {
		return w.subscription.Close()
	}
	return w.stream.Close()
}
