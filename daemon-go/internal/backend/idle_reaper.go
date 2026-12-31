package backend

import (
	"context"
	"encoding/json"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// StartIdleReaper retires resumable runtimes on the Rust daemon's cadence.
// Memory pressure bypasses age, never disabled cleanup or eligibility checks.
func (b *StableRuntimeBackend) StartIdleReaper(parent context.Context, pressure <-chan struct{}, readSettings func() ([]byte, error), report func(error)) func() {
	ctx, cancel := context.WithCancel(parent)
	done := make(chan struct{})
	go func() {
		defer close(done)
		ticker := time.NewTicker(time.Minute)
		defer ticker.Stop()
		for {
			var shed bool
			select {
			case <-ctx.Done():
				return
			case <-ticker.C:
			case _, ok := <-pressure:
				if !ok {
					pressure = nil
					continue
				}
				shed = true
			}
			raw, err := readSettings()
			if err == nil {
				var settings struct {
					Seconds *uint64 `json:"runtime_idle_timeout_secs"`
				}
				if err = json.Unmarshal(raw, &settings); err == nil {
					seconds := uint64(1800)
					if settings.Seconds != nil {
						seconds = *settings.Seconds
					}
					if seconds > 0 {
						err = b.reapIdle(ctx, time.Now(), seconds, shed)
					}
				}
			}
			if err != nil && ctx.Err() == nil {
				report(err)
			}
		}
	}()
	return func() { cancel(); <-done }
}

func (b *StableRuntimeBackend) reapIdle(ctx context.Context, now time.Time, seconds uint64, shed bool) error {
	if seconds == 0 {
		return nil
	}
	leave, err := b.IdleGate.Enter()
	if err != nil {
		return nil
	}
	defer leave()
	b.mu.Lock()
	routes := make(map[string]*stableStopRoute, len(b.routes))
	for id, r := range b.routes {
		routes[id] = r
	}
	b.mu.Unlock()
	var failures []error
	for task, r := range routes {
		if err := ctx.Err(); err != nil {
			return err
		}
		if !r.mu.TryLock() {
			continue
		}
		last := r.lastActive
		_, managed := r.owner.(*storage.ManagedStableAttachment)
		eligible := managed && r.recoveryReady && !last.IsZero() && !now.Before(last) && (shed || uint64(now.Sub(last)/time.Second) >= seconds)
		r.mu.Unlock()
		if !eligible || !b.Sessions.RuntimeEvictable(task, b.Start != nil && b.Start.PersistentCodex) {
			continue
		}
		if err := b.reapIdleRoute(ctx, task, r, last); err != nil && !errors.Is(err, storage.ErrRuntimeWorkUnsettled) && !errors.Is(err, storage.ErrSwitchReplayChanged) {
			failures = append(failures, err)
		}
		// A pressure sample authorizes only one intervention. Wait for
		// another observation after teardown before picking another route.
		if shed {
			break
		}
	}
	return errors.Join(failures...)
}

func (b *StableRuntimeBackend) reapIdleRoute(ctx context.Context, task string, route *stableStopRoute, observed time.Time) error {
	release, err := b.LockBossTaskLifecycles(ctx, task)
	if err != nil {
		return err
	}
	defer release()
	command, err := runtimeUUID()
	if err != nil {
		return err
	}
	return b.withProviderSwitch(ctx, task, command, func(stop func() error) error {
		// withProviderSwitch owns the route mutex and checks the exact pointer.
		if !route.recoveryReady || !observed.Equal(route.lastActive) {
			return storage.ErrRuntimeWorkUnsettled
		}
		return stop()
	}, nil, route)
}
