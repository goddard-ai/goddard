package boss

import (
	"context"
	"errors"
	"time"
)

// QueueWorker serializes scheduler cycles until its daemon context ends.
type QueueWorker struct {
	wake chan struct{}
	done chan struct{}
}

// StartQueueWorker runs the initial reconciliation, then responds to wakes or
// the next reconciliation deadline. Reconcile runs before each batch and
// Finish runs after the dispatch passes settle. NextCheck supplies the bounded
// retry interval from the daemon's pending work and reminder state.
func StartQueueWorker(
	ctx context.Context,
	reconcile func(context.Context) error,
	dispatch func(context.Context) (bool, error),
	finish func(context.Context) error,
	nextCheck func(context.Context) time.Duration,
	report func(error),
) (*QueueWorker, error) {
	if ctx == nil || reconcile == nil || dispatch == nil || finish == nil || nextCheck == nil || report == nil {
		return nil, errors.New("Boss queue worker is unavailable")
	}
	worker := &QueueWorker{wake: make(chan struct{}, 1), done: make(chan struct{})}
	go func() {
		defer close(worker.done)
		for ctx.Err() == nil {
			if err := reconcile(ctx); err != nil {
				report(err)
			} else {
				for ctx.Err() == nil {
					progressed, err := dispatch(ctx)
					if err != nil {
						report(err)
					}
					if !progressed {
						break
					}
				}
				if ctx.Err() == nil {
					if err := finish(ctx); err != nil {
						report(err)
					}
				}
			}
			delay := nextCheck(ctx)
			if delay <= 0 {
				delay = time.Second
			}
			timer := time.NewTimer(delay)
			select {
			case <-ctx.Done():
			case <-worker.wake:
			case <-timer.C:
			}
			timer.Stop()
		}
	}()
	return worker, nil
}

// Wake schedules a cycle and preserves a wake that arrives during dispatch.
func (w *QueueWorker) Wake() {
	select {
	case w.wake <- struct{}{}:
	default:
	}
}

// Done closes once the last in-flight scheduler operation has returned.
func (w *QueueWorker) Done() <-chan struct{} { return w.done }
