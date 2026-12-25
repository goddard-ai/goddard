//go:build unix

package startup

import (
	"context"
	"errors"
	"syscall"
	"time"
)

func ParentMonitoringSupported() bool { return true }

// WatchParent mirrors the Rust daemon's 500 ms parent watchdog.
func WatchParent(ctx context.Context, pid uint32, cancel context.CancelFunc) {
	ticker := time.NewTicker(500 * time.Millisecond)
	defer ticker.Stop()
	for {
		err := syscall.Kill(int(int32(pid)), 0)
		if err != nil && !errors.Is(err, syscall.EPERM) {
			cancel()
			return
		}
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
		}
	}
}
