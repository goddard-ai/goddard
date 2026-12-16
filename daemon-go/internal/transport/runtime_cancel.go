package transport

import (
	"context"
	"errors"
	"sync"
	"sync/atomic"
)

var ErrRuntimeStopped = errors.New("runtime operation stopped")

type runtimeCancellationKey struct{}

// RuntimeCancellation gates final provider enqueue against a stop signal.
// Interrupt callbacks must be nonblocking and must not reenter RuntimeQueues.
type RuntimeCancellation struct {
	mu        sync.Mutex
	runtime   string
	interrupt func()
	prebind   bool
	done      chan struct{}
	cancelled atomic.Bool
	settled   atomic.Bool
	signalled *RuntimeCancellation
}

// CancellationFromContext returns the current mailbox operation, if any.
func CancellationFromContext(ctx context.Context) *RuntimeCancellation {
	value, _ := ctx.Value(runtimeCancellationKey{}).(*RuntimeCancellation)
	return value
}

// BindRuntime binds the driver actually owning this operation.
func (c *RuntimeCancellation) BindRuntime(runtime string, interrupt func()) error {
	if interrupt == nil {
		return errors.New("nil runtime interrupt")
	}
	c.mu.Lock()
	if c.interrupt != nil {
		c.mu.Unlock()
		return errors.New("runtime already bound")
	}
	if c.prebind && c.runtime != runtime && c.cancelled.Load() {
		c.mu.Unlock()
		return ErrRuntimeStopped
	}
	c.runtime = runtime
	c.interrupt = interrupt
	c.prebind = false
	cancelled := c.cancelled.Load()
	c.mu.Unlock()
	if cancelled {
		interrupt()
	}
	return nil
}

// Deliver executes only the final nonblocking enqueue while excluding Stop.
func (c *RuntimeCancellation) Deliver(enqueue func() error) error {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.cancelled.Load() {
		return ErrRuntimeStopped
	}
	return enqueue()
}
func (c *RuntimeCancellation) IsCancelled() bool { return c.cancelled.Load() }

// Done closes when Stop signals this operation, including before binding.
func (c *RuntimeCancellation) Done() <-chan struct{} {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.done == nil {
		c.done = make(chan struct{})
		if c.cancelled.Load() {
			close(c.done)
		}
	}
	return c.done
}

// SettleOperation marks the operation fully reconciled, not merely signalled.
func (c *RuntimeCancellation) SettleOperation() { c.settled.Store(true) }

// SignalledOperationSettled lets an ordered Stop recognize its own retired operation.
func (c *RuntimeCancellation) SignalledOperationSettled() bool {
	return c.signalled != nil && c.signalled.settled.Load()
}
func (c *RuntimeCancellation) signal(runtime string) bool {
	c.mu.Lock()
	if c.runtime != runtime || (c.interrupt == nil && !c.prebind) {
		c.mu.Unlock()
		return false
	}
	wasCancelled := c.cancelled.Swap(true)
	if !wasCancelled && c.done != nil {
		close(c.done)
	}
	signal := c.interrupt
	c.mu.Unlock()
	if signal != nil {
		signal()
	}
	return true
}
