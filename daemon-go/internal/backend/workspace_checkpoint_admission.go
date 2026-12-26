package backend

import (
	"context"
	"errors"
	"sync"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

const checkpointAdmissionLimit = 64

// Start and end captures have separate worker limits and share the canonical
// checkout lane. A waiter takes a worker only after it owns its checkout.
type workspaceCheckpointAdmission struct {
	once   sync.Once
	mu     sync.Mutex
	lanes  map[string]*workspaceCheckpointLane
	starts workspaceCheckpointPool
	ends   workspaceCheckpointPool
}

type workspaceCheckpointLane struct {
	token chan struct{}
	users int
}

type workspaceCheckpointPool struct {
	admitted int
	bytes    int
	workers  chan struct{}
}

func (a *workspaceCheckpointAdmission) acquire(ctx context.Context, cwd string, end bool, size int) (string, func(), error) {
	a.once.Do(func() {
		a.lanes = make(map[string]*workspaceCheckpointLane)
		a.starts = workspaceCheckpointPool{workers: make(chan struct{}, 3)}
		a.ends = workspaceCheckpointPool{workers: make(chan struct{}, 2)}
	})
	pool := &a.starts
	if end {
		pool = &a.ends
	}
	a.mu.Lock()
	if pool.admitted >= checkpointAdmissionLimit || size > transport.MaxWireMessageBytes-pool.bytes {
		a.mu.Unlock()
		return "", nil, errors.New("daemon is busy preparing turn checkpoints; retry shortly")
	}
	pool.admitted++
	pool.bytes += size
	a.mu.Unlock()
	cwd, err := canonicalExisting(cwd)
	if err != nil {
		a.mu.Lock()
		pool.admitted--
		pool.bytes -= size
		a.mu.Unlock()
		return "", nil, err
	}

	a.mu.Lock()
	lane := a.lanes[cwd]
	if lane == nil {
		lane = &workspaceCheckpointLane{token: make(chan struct{}, 1)}
		a.lanes[cwd] = lane
	}
	lane.users++
	a.mu.Unlock()
	drop := func() {
		a.mu.Lock()
		lane.users--
		if lane.users == 0 {
			delete(a.lanes, cwd)
		}
		pool.admitted--
		pool.bytes -= size
		a.mu.Unlock()
	}
	if err := acquireCheckpointSlot(ctx, lane.token); err != nil {
		drop()
		return "", nil, err
	}
	if err := acquireCheckpointSlot(ctx, pool.workers); err != nil {
		<-lane.token
		drop()
		return "", nil, err
	}
	return cwd, func() {
		<-pool.workers
		<-lane.token
		drop()
	}, nil
}

func acquireCheckpointSlot(ctx context.Context, slot chan struct{}) error {
	select {
	case slot <- struct{}{}:
		if err := ctx.Err(); err != nil {
			<-slot
			return err
		}
		return nil
	case <-ctx.Done():
		return ctx.Err()
	}
}
