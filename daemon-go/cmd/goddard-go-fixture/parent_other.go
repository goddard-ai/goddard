//go:build !unix

package main

import "context"

func fixtureParentSupported() bool { return false }

// Parent monitoring is not yet implemented on this platform.
func watchFixtureParent(ctx context.Context, _ uint32, _ context.CancelFunc) { <-ctx.Done() }
