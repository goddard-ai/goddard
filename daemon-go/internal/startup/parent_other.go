//go:build !unix

package startup

import "context"

func ParentMonitoringSupported() bool { return false }

// Parent monitoring is not yet implemented on this platform.
func WatchParent(ctx context.Context, _ uint32, _ context.CancelFunc) { <-ctx.Done() }
