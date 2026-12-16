package backend

import (
	"context"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// WithProviderSwitch fences admission, event application and route replacement
// through planning, confirmed host termination, durable commit and retirement.
func (b *StableRuntimeBackend) WithProviderSwitch(ctx context.Context, taskID, commandID string, run func(func() error) error) error {
	task, err := wireuuid.Normalize(taskID)
	if err != nil {
		return err
	}
	if b == nil || b.Sessions == nil || run == nil {
		return errors.New("provider switch coordination is unavailable")
	}
	return b.retireRuntimeSet([]string{task}, func() error {
		b.mu.Lock()
		route := b.routes[task]
		b.mu.Unlock()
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
			if link != nil {
				if route == nil {
					return errors.New("the surviving provider runtime must be attached before switching")
				}
				owner, ok := route.owner.(interface {
					StopProviderSessionForSwitch(context.Context, string) (runtimeipc.CommandReceipt, error)
				})
				if !ok {
					return errors.New("the surviving provider runtime must be attached before switching")
				}
				if _, err = owner.StopProviderSessionForSwitch(ctx, commandID); err != nil {
					return err
				}
			}
			stopped = true
			return nil
		}
		if err := run(stop); err != nil {
			return err
		}
		if !stopped {
			return errors.New("provider switch did not confirm the runtime stop")
		}
		return nil
	}, true)
}
