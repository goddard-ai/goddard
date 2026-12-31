package backend

import (
	"context"
	"errors"
	"sync/atomic"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type stableEventWaiterOwner interface {
	OpenEventWaiter(context.Context) (*storage.StableEventWaiter, error)
}
type stableInitialReplayer interface {
	CatchUpInitial(context.Context, uint64, uint64, func() (string, error), func([]storage.StableDriverEvent), func() bool) error
}
type runtimeEventPump struct {
	cancel  context.CancelFunc
	ctx     context.Context
	stopped atomic.Bool
	wake    chan struct{}
}

// The caller holds route.mu. A stopped pump fences recovery even before its
// cleanup can acquire that lock.
func (route *stableStopRoute) canRecover() bool {
	pump := route.pump
	if !route.recoveryReady || pump == nil || pump.ctx == nil || pump.ctx.Err() != nil || pump.stopped.Load() {
		return false
	}
	controls, ok := route.owner.(interface{ RecoveryControlsReady() bool })
	if !ok || !controls.RecoveryControlsReady() {
		return false
	}
	return pump.ctx.Err() == nil && !pump.stopped.Load()
}

// RuntimePumpExit distinguishes a committed provider exit from cancellation.
type RuntimePumpExit struct {
	Terminated bool
	Err        error
}

// StartRuntimeEvents starts one supervised event pump for a bound runtime.
// The caller owns the context and must consume the result. A failure requires
// reconciliation; committed termination retires the bound runtime owner.
func (b *StableRuntimeBackend) StartRuntimeEvents(ctx context.Context, taskID, runtimeID string) (<-chan RuntimePumpExit, error) {
	task, err := wireuuid.Normalize(taskID)
	if err != nil {
		return nil, err
	}
	runtime, err := wireuuid.Normalize(runtimeID)
	if err != nil {
		return nil, err
	}
	b.mu.Lock()
	route := b.routes[task]
	b.mu.Unlock()
	if route == nil {
		return nil, errors.New("daemon session is not running")
	}
	route.mu.Lock()
	defer route.mu.Unlock()
	return b.startRuntimeEventsLocked(ctx, ctx, task, runtime, route)
}

// The route is locked from before it becomes visible until initial replay is
// published and acknowledged. This also prevents an early Stop or prompt.
func (b *StableRuntimeBackend) startRuntimeEventsLocked(ctx, lifetime context.Context, task, runtime string, route *stableStopRoute) (<-chan RuntimePumpExit, error) {
	b.mu.Lock()
	current := b.routes[task] == route && route.runtime == runtime
	b.mu.Unlock()
	if !current {
		return nil, errors.New("daemon runtime was replaced")
	}
	if route.pump != nil {
		return nil, errors.New("runtime event pump is already running")
	}
	owner, ok := route.owner.(stableEventWaiterOwner)
	if !ok {
		return nil, errors.New("stable runtime cannot wait for events")
	}
	waiter, err := owner.OpenEventWaiter(ctx)
	if err != nil {
		return nil, err
	}
	drainQueue := b.ExperimentalAgentQueueDrain || route.localQueue || route.composer != nil || route.reports != nil
	if drainQueue && !waiter.CanWake() {
		_ = waiter.Close()
		return nil, errors.New("agent queue requires a wakeable event subscription")
	}
	restorer, canRestore := route.owner.(interface {
		TakeRestoredRequests(context.Context, uint64, uint64, func() (string, error)) ([]storage.StableRequestEvent, error)
	})
	if canRestore {
		newID := b.NewID
		if newID == nil {
			newID = runtimeUUID
		}
		now := time.Now()
		seconds, millis := uint64(now.Unix()), uint64(now.UnixMilli())
		if b.Now != nil {
			seconds = b.Now()
			millis = seconds * 1000
		}
		events, err := restorer.TakeRestoredRequests(ctx, seconds, millis, newID)
		if err != nil {
			_ = waiter.Close()
			return nil, err
		}
		for _, event := range events {
			b.Hub.Emit(task, runtime, transport.DriverEvent{Kind: event.Kind, Payload: event.Payload}, true)
		}
	}
	replayer, canReplay := route.owner.(stableInitialReplayer)
	if canReplay {
		newID := b.NewID
		if newID == nil {
			newID = runtimeUUID
		}
		now := time.Now()
		seconds, millis := uint64(now.Unix()), uint64(now.UnixMilli())
		if b.Now != nil {
			seconds = b.Now()
			millis = seconds * 1000
		}
		if err := replayer.CatchUpInitial(ctx, seconds, millis, newID, func(events []storage.StableDriverEvent) {
			for _, event := range events {
				b.Hub.Emit(task, runtime, transport.DriverEvent{Kind: event.Kind, Payload: event.Payload}, event.Replayable)
			}
		}, func() bool { return b.Hub.NeedsSettlementSnapshot(task) }); err != nil {
			_ = waiter.Close()
			return nil, err
		}
	}
	pumpCtx, cancel := context.WithCancel(lifetime)
	pump := &runtimeEventPump{cancel: cancel, ctx: pumpCtx}
	if drainQueue {
		pump.wake = make(chan struct{}, 1)
	}
	route.pump = pump
	if pump.wake != nil {
		b.mu.Lock()
		route.queuePump = pump
		b.mu.Unlock()
	}
	route.recoveryReady = canRestore && canReplay
	result := make(chan RuntimePumpExit, 1)
	go func() {
		var exit RuntimePumpExit
		retryDelay := 100 * time.Millisecond
		defer func() {
			pump.stopped.Store(true)
			b.mu.Lock()
			if route.queuePump == pump {
				route.queuePump = nil
			}
			b.mu.Unlock()
			_ = waiter.Close()
			exit = finishRuntimePump(route, pump, pumpCtx, exit)
			cancel()
			result <- exit
			close(result)
		}()
		for {
			if pumpCtx.Err() != nil {
				return
			}
			page, err := b.pollRuntime(pumpCtx, task, runtime)
			if err != nil {
				if pumpCtx.Err() == nil {
					exit.Err = err
				}
				return
			}
			if page.Terminated {
				exit.Terminated = true
				return
			}
			if pump.wake != nil {
				if !page.CaughtUp() {
					continue
				}
				if err = b.drainAgentQueue(pumpCtx, task, runtime, route); err != nil {
					if errors.Is(err, storage.ErrAgentQueueRetry) {
						timer := time.NewTimer(retryDelay)
						if retryDelay < 2*time.Second {
							retryDelay *= 2
							if retryDelay > 2*time.Second {
								retryDelay = 2 * time.Second
							}
						}
						select {
						case <-timer.C:
						case <-pumpCtx.Done():
							timer.Stop()
							return
						}
						continue
					}
					if pumpCtx.Err() == nil {
						exit.Err = err
					}
					return
				}
				retryDelay = 100 * time.Millisecond
				_, err = waiter.WaitOrWake(pumpCtx, pump.wake)
			} else {
				err = waiter.Wait(pumpCtx)
			}
			if err != nil {
				if pumpCtx.Err() == nil {
					exit.Err = err
				}
				return
			}
		}
	}()
	return result, nil
}

// Retirement owns the route gate until it cancels the pump. A stream can
// close before that cancellation is visible; check again under the same gate
// so a committed retirement does not look like a supervision failure.
func finishRuntimePump(route *stableStopRoute, pump *runtimeEventPump, ctx context.Context, exit RuntimePumpExit) RuntimePumpExit {
	route.mu.Lock()
	defer route.mu.Unlock()
	if ctx.Err() != nil {
		exit.Err = nil
	}
	if route.pump == pump {
		route.pump = nil
		route.recoveryReady = false
		route.queueReady = false
	}
	return exit
}
