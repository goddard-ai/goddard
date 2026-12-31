package backend

import (
	"context"
	"encoding/json"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type stablePoller interface {
	PollAndNotify(context.Context, uint64, uint64, uint64, func() (string, error), func([]storage.StableDriverEvent), func() bool) (storage.StablePageResult, error)
}

// PollRuntime applies one immediately available page for an explicitly bound
// runtime and publishes its committed events in order. The owner must schedule
// polling and stop after any error; reattachment reconciles uncertain outcomes.
func (b *StableRuntimeBackend) PollRuntime(ctx context.Context, taskID, runtimeID string) (bool, error) {
	result, err := b.pollRuntime(ctx, taskID, runtimeID)
	return result.Committed, err
}

func (b *StableRuntimeBackend) pollRuntime(ctx context.Context, taskID, runtimeID string) (storage.StablePageResult, error) {
	return b.pollRuntimeExpected(ctx, taskID, runtimeID, nil)
}

// When expected is set, do not poll a replacement owner even if its runtime
// identity happens to match the route that requested catch-up.
func (b *StableRuntimeBackend) pollRuntimeExpected(ctx context.Context, taskID, runtimeID string, expected *stableStopRoute) (storage.StablePageResult, error) {
	task, err := wireuuid.Normalize(taskID)
	if err != nil {
		return storage.StablePageResult{}, err
	}
	runtime, err := wireuuid.Normalize(runtimeID)
	if err != nil {
		return storage.StablePageResult{}, err
	}
	b.mu.Lock()
	route := b.routes[task]
	b.mu.Unlock()
	if route == nil {
		return storage.StablePageResult{}, errors.New("daemon session is not running")
	}
	route.mu.Lock()
	defer route.mu.Unlock()
	b.mu.Lock()
	current := b.routes[task] == route && route.runtime == runtime && (expected == nil || expected == route)
	b.mu.Unlock()
	if !current {
		return storage.StablePageResult{}, errors.New("daemon runtime was replaced")
	}
	if expected != nil && (route.pump == nil || route.pump.ctx == nil || route.pump.ctx.Err() != nil || route.pump.stopped.Load()) {
		return storage.StablePageResult{}, errors.New("runtime event pump is not running")
	}
	poller, ok := route.owner.(stablePoller)
	if !ok {
		return storage.StablePageResult{}, errors.New("stable runtime cannot poll events")
	}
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
	interrupt := false
	result, err := poller.PollAndNotify(ctx, 0, seconds, millis, newID, func(events []storage.StableDriverEvent) {
		if len(events) > 0 {
			route.lastActive = time.Now()
		}
		for _, event := range events {
			if route.observePlan != nil && route.observePlan(event.Kind, event.Payload) {
				route.planBlocked = true
				route.observePlan = nil
				interrupt = true
			}
			if event.Kind == "turnFinished" || event.Kind == "turnCancelled" || event.Kind == "processExited" {
				interrupt = false
			}
			if event.Kind == "turnFinished" && route.index != nil {
				route.index.refresh(b.Start.Context, false)
			}
			b.Hub.Emit(task, runtime, transport.DriverEvent{Kind: event.Kind, Payload: event.Payload}, event.Replayable)
		}
	}, func() bool { return b.Hub.NeedsSettlementSnapshot(task) })
	// PollAndNotify publishes under the attachment lock. Cancel only once
	// it returns, while the route lock still pins the reporting runtime.
	if interrupt && !result.Terminated {
		id, idErr := newID()
		if idErr != nil {
			return result, errors.Join(err, result.AckErr, idErr)
		}
		labels := storage.StopLabels{Stopped: "Required plan blocked", BeforeStart: "Required plan blocked"}
		var persistErr error
		_, stopErr := route.owner.StopCurrentAndNotify(ctx, id, seconds, labels, newID, func(e error) {
			persistErr = e
			b.Hub.Emit(task, runtime, transport.DriverEvent{Kind: "turnCancelled", Payload: json.RawMessage("null")}, true)
		})
		if stopErr != nil || persistErr != nil {
			return result, errors.Join(err, result.AckErr, stopErr, persistErr)
		}
	}
	if err != nil {
		return result, err
	}
	if result.AckErr != nil {
		return result, result.AckErr
	}
	if result.Terminated {
		// Keep the route gate through local detachment and retirement. An
		// attach triggered by processExited must not see this runtime again.
		var closeErr error
		if owner, ok := route.owner.(interface{ Close() error }); ok {
			closeErr = owner.Close()
		}
		b.mu.Lock()
		if b.routes[task] == route {
			delete(b.routes, task)
			route.retire()
			b.Hub.EndRuntime(task, &runtime)
		}
		b.mu.Unlock()
		if closeErr != nil {
			return result, closeErr
		}
	}
	return result, nil
}
