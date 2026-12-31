package backend

import (
	"context"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/runtimeipc"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

// StopBossProviderRuntime terminates the currently linked provider and retires
// its desktop route. The caller owns the Boss task lifecycle and has already
// persisted stop intent. The provider stop journal handles interrupted
// termination and final event replay against the same host generation.
func (b *StableRuntimeBackend) StopBossProviderRuntime(ctx context.Context, task string) error {
	newID := b.NewID
	if newID == nil {
		newID = runtimeUUID
	}
	command, err := newID()
	if err != nil {
		return err
	}
	interrupted := false
	interrupt := func(owner any) error {
		if interrupted {
			return nil
		}
		active, ok := owner.(interface {
			StopCurrent(context.Context, string, uint64, storage.StopLabels, func() (string, error)) (runtimeipc.CommandReceipt, error)
		})
		if !ok {
			return errors.New("Boss runtime cannot interrupt its active turn")
		}
		id, err := newID()
		if err != nil {
			return err
		}
		now := uint64(time.Now().Unix())
		if b.Now != nil {
			now = b.Now()
		}
		labels := storage.StopLabels{Stopped: "Stopped by supervisor", BeforeStart: "Stopped by supervisor"}
		if _, err := active.StopCurrent(ctx, id, now, labels, newID); err != nil && !errors.Is(err, storage.ErrDeferredCancellationUnsettled) {
			return err
		}
		interrupted = true
		return nil
	}
	retry := time.NewTicker(25 * time.Millisecond)
	defer retry.Stop()
	timeout := time.NewTimer(2 * time.Second)
	defer timeout.Stop()
	for {
		err = b.withProviderSwitch(ctx, task, command, func(stop func() error) error {
			return stop()
		}, interrupt, nil)
		if !errors.Is(err, storage.ErrSwitchReplayChanged) && !errors.Is(err, storage.ErrRuntimeWorkUnsettled) && !errors.Is(err, storage.ErrProviderTerminationPending) && !errors.Is(err, storage.ErrProviderStopReconciliation) {
			return err
		}
		// Replay may retire the link or advance the cursor of a live host.
		// Re-enter under the route fence in either case.
		select {
		case <-ctx.Done():
			return ctx.Err()
		case <-timeout.C:
			return err
		case <-retry.C:
		}
	}
}
