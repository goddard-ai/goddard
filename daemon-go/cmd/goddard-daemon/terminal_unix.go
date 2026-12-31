//go:build darwin || linux

package main

import (
	"path/filepath"

	"github.com/goddard-ai/goddard/daemon-go/internal/backend"
)

func installTerminals(runtime *backend.StableRuntimeBackend, root string) (func() int, func() (int, bool), func()) {
	terminals := &backend.TerminalBackend{
		Hub: runtime.Hub, Fallback: runtime.Fallback, Scripts: filepath.Join(root, "commands"),
		TaskExists: runtime.Sessions.HasSession,
	}
	runtime.Fallback = terminals
	runtime.RetireTerminals = terminals.Retire
	return terminals.Count, terminals.TryCount, terminals.Close
}
