package backend

import (
	"context"
	"sort"
	"sync"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type taskLifecycle struct {
	token chan struct{}
	users int
}

// LockBossTaskLifecycles serializes Boss lifecycle decisions for the supplied
// tasks. Multi-task operations acquire in the same order, including when
// ownership transfers run in opposite directions.
func (b *StableRuntimeBackend) LockBossTaskLifecycles(ctx context.Context, tasks ...string) (func(), error) {
	ids := make([]string, 0, len(tasks))
	for _, task := range tasks {
		id, err := wireuuid.Normalize(task)
		if err != nil {
			return nil, err
		}
		ids = append(ids, id)
	}
	sort.Strings(ids)
	type claim struct {
		id       string
		gate     *taskLifecycle
		acquired bool
	}
	claims := make([]claim, 0, len(ids))
	var once sync.Once
	release := func() {
		once.Do(func() {
			b.mu.Lock()
			defer b.mu.Unlock()
			for i := len(claims) - 1; i >= 0; i-- {
				entry := claims[i]
				if entry.acquired {
					<-entry.gate.token
				}
				entry.gate.users--
				if entry.gate.users == 0 {
					delete(b.taskLifecycles, entry.id)
				}
			}
		})
	}
	for i, id := range ids {
		if i > 0 && id == ids[i-1] {
			continue
		}
		b.mu.Lock()
		if b.taskLifecycles == nil {
			b.taskLifecycles = make(map[string]*taskLifecycle)
		}
		gate := b.taskLifecycles[id]
		if gate == nil {
			gate = &taskLifecycle{token: make(chan struct{}, 1)}
			b.taskLifecycles[id] = gate
		}
		gate.users++
		b.mu.Unlock()
		claims = append(claims, claim{id: id, gate: gate})
		select {
		case gate.token <- struct{}{}:
			claims[len(claims)-1].acquired = true
		case <-ctx.Done():
			release()
			return nil, ctx.Err()
		}
	}
	if err := ctx.Err(); err != nil {
		release()
		return nil, err
	}
	return release, nil
}
