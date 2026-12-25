package storage

import (
	"errors"
	"testing"
)

func TestAgentStopHoldTracksTaskRemoval(t *testing.T) {
	const task = "10000000-0000-4000-8000-000000000001"
	m := NewStableRuntimeManager(nil, nil)
	m.agentUserStops = map[string]bool{task: true}
	failure := errors.New("removal failed")
	if err := m.WithTaskResourceRemoval([]string{task}, func() error { return failure }); !errors.Is(err, failure) || !m.agentUserStops[task] {
		t.Fatalf("failed removal released Stop hold: %v", err)
	}
	if err := m.WithTaskResourceRemoval([]string{task}, func() error { return nil }); err != nil || m.agentUserStops[task] {
		t.Fatalf("successful removal retained Stop hold: %v", err)
	}
}
