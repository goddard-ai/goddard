// Package subprocess limits concurrent bounded-duration child processes.
package subprocess

import (
	"context"
	"maps"
	"os/exec"
	"sync"
	"time"
)

// Keep prompt-start snapshots and checkout status independently available
// when repository indexing or provider discovery occupies all shared slots.
type interactiveOperation struct{}
type processGate struct {
	shared, checkout, prompt chan struct{}
	mu                       sync.Mutex
	stats                    map[string]Sample
}

type Sample struct {
	Spawns    uint64 `json:"spawns"`
	InFlight  int    `json:"inFlight"`
	HoldMs    int64  `json:"holdMs"`
	MaxHoldMs int64  `json:"maxHoldMs"`
	WaitMs    int64  `json:"waitMs"`
	MaxWaitMs int64  `json:"maxWaitMs"`
}

func newProcessGate() *processGate {
	return &processGate{shared: make(chan struct{}, 7), checkout: make(chan struct{}, 1), prompt: make(chan struct{}, 1), stats: make(map[string]Sample)}
}

var daemonProcesses = newProcessGate()

func (g *processGate) snapshot() map[string]Sample {
	g.mu.Lock()
	defer g.mu.Unlock()
	return maps.Clone(g.stats)
}

// Labels are selected by call sites. Never put a user command, executable
// override, path or repository argument into the diagnostic log.
func (g *processGate) acquire(ctx context.Context, label string) (func(), error) {
	var reserved chan struct{}
	switch ctx.Value(interactiveOperation{}) {
	case "inspectCheckoutStatus":
		reserved = g.checkout
	case "captureTurnStart":
		reserved = g.prompt
	}
	g.mu.Lock()
	s := g.stats[label]
	s.InFlight++
	g.stats[label] = s
	g.mu.Unlock()
	start := time.Now()
	wait, cancel := context.WithTimeout(ctx, time.Minute)
	defer cancel()
	var slot chan struct{}
	select {
	case reserved <- struct{}{}:
		slot = reserved
	default:
		select {
		case reserved <- struct{}{}:
			slot = reserved
		case g.shared <- struct{}{}:
			slot = g.shared
		case <-wait.Done():
		}
	}
	held := time.Now()
	ms := held.Sub(start).Milliseconds()
	g.mu.Lock()
	s = g.stats[label]
	s.WaitMs += ms
	s.MaxWaitMs = max(s.MaxWaitMs, ms)
	err := wait.Err()
	if err != nil {
		s.InFlight--
	}
	g.stats[label] = s
	g.mu.Unlock()
	if err != nil {
		if slot != nil {
			<-slot
		}
		return nil, err
	}
	return func() {
		duration := time.Since(held).Milliseconds()
		<-slot
		g.mu.Lock()
		defer g.mu.Unlock()
		current := g.stats[label]
		current.InFlight--
		current.Spawns++
		current.HoldMs += duration
		current.MaxHoldMs = max(current.MaxHoldMs, duration)
		g.stats[label] = current
	}, nil
}

func Run(ctx context.Context, cmd *exec.Cmd, label string) error {
	release, err := daemonProcesses.acquire(ctx, label)
	if err != nil {
		return err
	}
	defer release()
	return cmd.Run()
}

func WithInteractive(ctx context.Context, operation string) context.Context {
	return context.WithValue(ctx, interactiveOperation{}, operation)
}

func Snapshot() map[string]Sample { return daemonProcesses.snapshot() }

func Acquire(ctx context.Context, label string) (func(), error) {
	return daemonProcesses.acquire(ctx, label)
}

func Output(ctx context.Context, cmd *exec.Cmd, label string) ([]byte, error) {
	release, err := Acquire(ctx, label)
	if err != nil {
		return nil, err
	}
	defer release()
	return cmd.Output()
}
