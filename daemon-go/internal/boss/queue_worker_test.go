package boss

import (
	"context"
	"testing"
	"time"
)

func TestQueueWorkerRepeatsProgressAndKeepsWakeDuringDispatch(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	started, resume, finished := make(chan struct{}), make(chan struct{}), make(chan int, 3)
	calls := 0
	worker, err := StartQueueWorker(ctx,
		func(context.Context) error { return nil },
		func(ctx context.Context) (bool, error) {
			calls++
			if calls == 1 {
				close(started)
				select {
				case <-resume:
				case <-ctx.Done():
				}
			}
			return calls == 1, nil
		},
		func(context.Context) error { finished <- calls; return nil },
		func(context.Context) time.Duration { return time.Hour },
		func(err error) { t.Error(err) },
	)
	if err != nil {
		t.Fatal(err)
	}
	select {
	case <-started:
	case <-ctx.Done():
		t.Fatal("initial dispatch did not start")
	}
	worker.Wake()
	worker.Wake()
	close(resume)
	for _, want := range []int{2, 3} {
		select {
		case got := <-finished:
			if got != want {
				t.Fatalf("cycle settled after %d passes, want %d", got, want)
			}
		case <-ctx.Done():
			t.Fatal("scheduler lost a wake or failed to settle")
		}
	}
	cancel()
	select {
	case <-worker.Done():
	case <-time.After(time.Second):
		t.Fatal("scheduler failed to stop")
	}
}
