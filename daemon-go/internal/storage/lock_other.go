//go:build !unix

// Package storage holds the daemon's persistent-data primitives.
package storage

import "os"

// LockDataDirectory mirrors the Rust daemon's current non-Unix behavior.
func LockDataDirectory(_ string, _ func(string, ...any)) (*os.File, error) { return nil, nil }
