package backend

import (
	"context"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// WithProviderSwitch fences admission, event application and route replacement
// through planning, confirmed host termination, durable commit and retirement.
func (b *StableRuntimeBackend) WithProviderSwitch(ctx context.Context, taskID, commandID string, run func(func() error) error) error {
	return b.withProviderSwitch(ctx, taskID, commandID, run, nil, nil)
}

func (b *StableRuntimeBackend) withProviderSwitch(ctx context.Context, taskID, commandID string, run func(func() error) error, interrupt func(any) error, idle *stableStopRoute) error {
	task, err := wireuuid.Normalize(taskID)
	if err != nil {
		return err
	}
	if b == nil || b.Sessions == nil || run == nil {
		return errors.New("provider switch coordination is unavailable")
	}
	var changed error
	err = b.retireRuntimeSet([]string{task}, func() error {
		b.mu.Lock()
		route := b.routes[task]
		b.mu.Unlock()
		if idle != nil && route != idle {
			return storage.ErrRuntimeWorkUnsettled
		}
		called, stopped := false, false
		stop := func() error {
			if called {
				return errors.New("provider stop already attempted")
			}
			called = true
			link, err := b.Sessions.StableLinkForSession(ctx, task)
			if err != nil {
				return err
			}
			if idle != nil && link == nil {
				return storage.ErrRuntimeWorkUnsettled
			}
			if link != nil {
				type switchOwner interface {
					StopProviderSessionForSwitch(context.Context, string) (runtimeipc.CommandReceipt, error)
					ReplayStoppedProviderSwitch(context.Context, uint64, uint64, func() (string, error), func([]storage.StableDriverEvent)) error
				}
				var owner switchOwner
				var recovery bool
				if route == nil {
					cfg := b.Start
					if cfg == nil || cfg.Manager == nil || cfg.Root == "" || cfg.Credential == "" {
						return errors.New("the surviving provider runtime must be attached before switching")
					}
					attached, err := cfg.Manager.Reattach(ctx, task, cfg.Root, cfg.Credential, cfg.Hello)
					if err != nil {
						return err
					}
					defer attached.Close()
					owner, recovery = attached, attached.SwitchRecoveryPending()
					if !recovery {
						// Catch up a detached live provider before using the prepared
						// transcript boundary. A committed page makes that handoff stale.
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
						result, pollErr := attached.PollBeforeProviderSwitch(ctx, seconds, millis, newID)
						if pollErr != nil {
							return pollErr
						}
						if result.AckErr != nil {
							return result.AckErr
						}
						if result.Committed {
							return storage.ErrSwitchReplayChanged
						}
					}
				} else {
					var ok bool
					owner, ok = route.owner.(switchOwner)
					if !ok {
						return errors.New("the surviving provider runtime must be attached before switching")
					}
				}
				if !recovery {
					if idle != nil {
						managed, ok := owner.(*storage.ManagedStableAttachment)
						if !ok {
							return storage.ErrRuntimeWorkUnsettled
						}
						_, err = managed.StopIdleProviderSession(ctx, commandID, b.Start != nil && b.Start.PersistentCodex)
					} else {
						_, err = owner.StopProviderSessionForSwitch(ctx, commandID)
					}
					if err == nil {
						stopped = true
						return nil
					} else if interrupt != nil && errors.Is(err, storage.ErrRuntimeWorkUnsettled) {
						if interruptErr := interrupt(owner); interruptErr != nil {
							return interruptErr
						}
						return err
					} else if !errors.Is(err, storage.ErrSwitchReplayPending) {
						return err
					}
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
				return owner.ReplayStoppedProviderSwitch(ctx, seconds, millis, newID, func(events []storage.StableDriverEvent) {
					if route == nil {
						return
					}
					for _, event := range events {
						if event.Kind != "processExited" {
							b.Hub.Emit(task, route.runtime, transport.DriverEvent{Kind: event.Kind, Payload: event.Payload}, event.Replayable)
						}
					}
				})
			}
			stopped = true
			return nil
		}
		if err := run(stop); err != nil {
			if errors.Is(err, storage.ErrSwitchReplayChanged) || (interrupt != nil && errors.Is(err, storage.ErrProviderTerminationPending)) {
				changed = err
				return nil
			}
			return err
		}
		if !stopped {
			return errors.New("provider switch did not confirm the runtime stop")
		}
		return nil
	}, true)
	if err != nil {
		return err
	}
	return changed
}
