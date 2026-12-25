package backend

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"time"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/providers"
)

const shellSnapshotLimit = 4 << 20
const shellSnapshotInterval = time.Minute

// ProviderShellOwner retains one private shell snapshot. Concurrent refreshes
// share one capture, while waiting callers can still cancel independently.
type ProviderShellOwner struct {
	candidates     func() ([]string, error)
	mu             sync.Mutex
	values         []string
	refreshed      time.Time
	inflight       chan struct{}
	generation     uint64
	lookup         map[string]string
	lookupInflight chan struct{}
}

type providerShellSnapshot struct {
	values     []string
	generation uint64
}

func NewProviderShellOwner(shell string) (*ProviderShellOwner, error) {
	if !providerVersionSupported() || !filepath.IsAbs(shell) {
		return nil, errors.New("provider shell must be an absolute supported executable")
	}
	info, err := os.Stat(shell)
	if err != nil || !info.Mode().IsRegular() {
		return nil, errors.New("provider shell is unavailable")
	}
	return &ProviderShellOwner{candidates: func() ([]string, error) { return []string{shell}, nil }}, nil
}

// NewDefaultProviderShellOwner selects the same Unix shell candidates as the
// Rust daemon, reevaluating them whenever a capture or lookup is requested.
func NewDefaultProviderShellOwner() (*ProviderShellOwner, error) {
	if !providerVersionSupported() {
		return nil, errors.New("default provider shell is unavailable")
	}
	if _, err := defaultProviderShellCandidates(); err != nil {
		return nil, err
	}
	return &ProviderShellOwner{candidates: defaultProviderShellCandidates}, nil
}

func defaultProviderShellCandidates() ([]string, error) {
	account, err := accountDefaultShell()
	if err != nil {
		return nil, err
	}
	return providerShellCandidates(os.Getenv("SHELL"), account, runtime.GOOS), nil
}

func providerShellCandidates(inherited, account, platform string) []string {
	values := []string{inherited, account}
	switch platform {
	case "darwin":
		values = append(values, "/bin/zsh")
	case "linux":
		values = append(values, "/bin/bash", "/bin/sh")
	}
	seen := make(map[string]bool, len(values))
	result := make([]string, 0, len(values))
	for _, value := range values {
		if value != "" && !seen[value] {
			seen[value] = true
			result = append(result, value)
		}
	}
	return result
}

// Snapshot returns a copy. Captured environment values must never be logged.
func (o *ProviderShellOwner) Snapshot(ctx context.Context) ([]string, error) {
	snapshot, err := o.snapshot(ctx)
	return snapshot.values, err
}

func (o *ProviderShellOwner) snapshot(ctx context.Context) (providerShellSnapshot, error) {
	for {
		o.mu.Lock()
		if o.values != nil && time.Since(o.refreshed) < shellSnapshotInterval {
			result := providerShellSnapshot{values: append([]string(nil), o.values...), generation: o.generation}
			o.mu.Unlock()
			return result, nil
		}
		if wait := o.inflight; wait != nil {
			o.mu.Unlock()
			select {
			case <-wait:
				o.mu.Lock()
				result := providerShellSnapshot{values: append([]string(nil), o.values...), generation: o.generation}
				o.mu.Unlock()
				if result.values != nil {
					return result, nil
				}
				return providerShellSnapshot{}, errors.New("provider shell environment is unavailable")
			case <-ctx.Done():
				return providerShellSnapshot{}, ctx.Err()
			}
		}
		wait := make(chan struct{})
		o.inflight = wait
		o.mu.Unlock()
		shells, err := o.candidates()
		var values []string
		if err == nil {
			values, err = captureProviderShell(ctx, shells)
		}
		o.mu.Lock()
		if err == nil {
			o.values = values
			o.refreshed = time.Now()
			o.generation++
			o.lookup = nil
		}
		result := providerShellSnapshot{values: append([]string(nil), o.values...), generation: o.generation}
		o.inflight = nil
		close(wait)
		o.mu.Unlock()
		if result.values != nil {
			return result, nil
		}
		return providerShellSnapshot{}, errors.New("provider shell environment is unavailable")
	}
}

const shellLookupCommand = `for name in "$@"; do path=$(command -v "$name" 2>/dev/null) && printf '%s\0%s\0' "$name" "$path"; done > "$GODDARD_SHELL_ENV_CAPTURE_FILE"`

// lookupCommand caches a cohort for exactly the environment generation that
// requested it. A refresh invalidates results, including an in-flight lookup.
func (o *ProviderShellOwner) lookupCommand(ctx context.Context, generation uint64, name string) (string, bool, error) {
	for {
		o.mu.Lock()
		if generation != o.generation {
			o.mu.Unlock()
			return "", false, errors.New("provider shell environment changed")
		}
		if o.lookup != nil {
			path, ok := o.lookup[name]
			o.mu.Unlock()
			return path, ok, nil
		}
		if wait := o.lookupInflight; wait != nil {
			o.mu.Unlock()
			select {
			case <-wait:
				continue
			case <-ctx.Done():
				return "", false, ctx.Err()
			}
		}
		wait := make(chan struct{})
		o.lookupInflight = wait
		o.mu.Unlock()
		shells, err := o.candidates()
		var paths map[string]string
		if err == nil {
			paths, err = captureProviderCommands(ctx, shells)
		}
		o.mu.Lock()
		current := generation == o.generation
		if current && ctx.Err() == nil {
			if err != nil {
				paths = make(map[string]string)
			}
			o.lookup = paths
		}
		o.lookupInflight = nil
		close(wait)
		o.mu.Unlock()
		if !current {
			return "", false, errors.New("provider shell environment changed")
		}
		if err := ctx.Err(); err != nil {
			return "", false, err
		}
		path, ok := paths[name]
		return path, ok, nil
	}
}

func captureProviderCommands(ctx context.Context, shells []string) (map[string]string, error) {
	names := providers.ProviderCommands()
	allowed := make(map[string]bool, len(names))
	for _, name := range names {
		allowed[name] = true
	}
	for _, shell := range shells {
		if info, err := os.Stat(shell); err != nil || !info.Mode().IsRegular() {
			continue
		}
		for _, args := range [][]string{{"-i", "-l", "-c"}, {"-i", "-c"}} {
			attempt, cancel := context.WithTimeout(ctx, 3*time.Second)
			data, err := captureProviderShellFile(attempt, shell, args, shellLookupCommand, append([]string{"goddard-command-lookup"}, names...))
			cancel()
			if err == nil {
				result := make(map[string]string)
				parts := strings.Split(string(data), "\x00")
				for i := 0; i+1 < len(parts); i += 2 {
					name, path := parts[i], parts[i+1]
					if !utf8.ValidString(name) || !allowed[name] || !filepath.IsAbs(path) {
						continue
					}
					if info, err := os.Stat(path); err == nil && info.Mode().IsRegular() {
						result[name] = path
					}
				}
				return result, nil
			}
			if ctx.Err() != nil {
				return nil, ctx.Err()
			}
		}
	}
	return nil, errors.New("provider shell lookup failed")
}

func captureProviderShell(parent context.Context, shells []string) ([]string, error) {
	ctx, cancel := context.WithTimeout(parent, 5*time.Second)
	defer cancel()
	for _, shell := range shells {
		for _, args := range [][]string{{"-i", "-l", "-c"}, {"-l", "-c"}} {
			attempt := ctx
			stop := func() {}
			if args[0] == "-i" {
				attempt, stop = context.WithTimeout(ctx, 3*time.Second)
			}
			values, err := captureProviderShellAttempt(attempt, shell, args)
			stop()
			if err == nil {
				return values, nil
			}
			if ctx.Err() != nil {
				break
			}
		}
		if ctx.Err() != nil {
			break
		}
	}
	return nil, errors.New("provider shell capture failed")
}

func captureProviderShellAttempt(ctx context.Context, shell string, args []string) ([]string, error) {
	data, err := captureProviderShellFile(ctx, shell, args, `/usr/bin/env -0 > "$GODDARD_SHELL_ENV_CAPTURE_FILE"`, nil)
	if err != nil {
		return nil, err
	}
	var values []string
	for _, entry := range strings.Split(string(data), "\x00") {
		index := strings.IndexByte(entry, '=')
		if index <= 0 {
			continue
		}
		switch entry[:index] {
		case "GODDARD_SHELL_ENV_CAPTURE_FILE", "DISABLE_AUTO_UPDATE", "ZSH_TMUX_AUTOSTARTED", "ZSH_TMUX_AUTOSTART":
			continue
		}
		values = append(values, entry)
	}
	if len(values) == 0 {
		return nil, errors.New("provider shell capture is empty")
	}
	return values, nil
}
