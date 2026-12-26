//go:build !darwin && !linux

package main

import "github.com/goddard-ai/goddard/daemon-go/internal/backend"

func installTerminals(_ *backend.StableRuntimeBackend, _ string) (func() int, func()) {
	return func() int { return 0 }, func() {}
}
