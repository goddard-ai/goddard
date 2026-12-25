package backend

import (
	"context"
	"errors"
	"testing"
	"time"
)

func TestBossTaskLifecycleCancellationReleasesPartialPair(t *testing.T) {
	const first = "20000000-0000-4000-8000-000000000001"
	const second = "20000000-0000-4000-8000-000000000002"
	var backend StableRuntimeBackend
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	release, err := backend.LockBossTaskLifecycles(ctx, second)
	if err != nil {
		t.Fatal(err)
	}
	defer release()
	wait, stop := context.WithTimeout(ctx, 50*time.Millisecond)
	defer stop()
	if _, err := backend.LockBossTaskLifecycles(wait, second, first); !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("overlapping acquisition: %v", err)
	}
	firstRelease, err := backend.LockBossTaskLifecycles(ctx, first)
	if err != nil {
		t.Fatal(err)
	}
	firstRelease()
	release()
	both, err := backend.LockBossTaskLifecycles(ctx, first, second, first)
	if err != nil {
		t.Fatal(err)
	}
	both()
	if len(backend.taskLifecycles) != 0 {
		t.Fatal("released task lifecycle entries were retained")
	}
}
