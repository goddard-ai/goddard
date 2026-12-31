package subprocess

import (
	"context"
	"errors"
	"testing"
	"time"
)

func TestProcessGateReservesIndependentInteractiveSlots(t *testing.T) {
	gate := newProcessGate()
	ctx := t.Context()
	take := func(ctx context.Context, label string) func() {
		t.Helper()
		deadline, cancel := context.WithTimeout(ctx, time.Second)
		defer cancel()
		release, err := gate.acquire(deadline, label)
		if err != nil {
			t.Fatal(err)
		}
		return release
	}
	checkout := context.WithValue(ctx, interactiveOperation{}, "inspectCheckoutStatus")
	prompt := context.WithValue(ctx, interactiveOperation{}, "captureTurnStart")
	first := take(checkout, "checkout")
	if len(gate.shared) != 0 {
		t.Fatal("reserved slot should be preferred")
	}
	var releases []func()
	for i := 0; i < 7; i++ {
		releases = append(releases, take(ctx, "git"))
	}
	last := take(prompt, "start")
	blocked, cancel := context.WithTimeout(checkout, 20*time.Millisecond)
	defer cancel()
	if _, err := gate.acquire(blocked, "checkout"); !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("unexpected wait: %v", err)
	}
	first()
	last()
	snapshot := gate.snapshot()
	if snapshot["git"].InFlight != 7 || snapshot["checkout"].Spawns != 1 || snapshot["checkout"].InFlight != 0 || snapshot["checkout"].WaitMs == 0 || snapshot["start"].Spawns != 1 {
		t.Fatal(snapshot)
	}
	for _, release := range releases {
		release()
	}
	cancelled, stop := context.WithCancel(ctx)
	stop()
	if _, err := gate.acquire(cancelled, "git"); !errors.Is(err, context.Canceled) {
		t.Fatal(err)
	}
	if got := gate.snapshot()["git"]; got.Spawns != 7 || got.InFlight != 0 || len(gate.shared) != 0 || snapshot["git"].InFlight != 7 {
		t.Fatal(got)
	}
}
