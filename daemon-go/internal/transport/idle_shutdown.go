package transport

import (
	"errors"
	"sync"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// IdleShutdownGate serializes work admission with the service owner's
// prepare/commit handshake. Idle runs under the lock and must not enter it.
type IdleShutdownGate struct {
	Idle           func() bool
	mu             sync.Mutex
	work           int
	owner          *shutdownOwner
	request, token string
	deadline       time.Time
	committed      bool
}

type shutdownOwner struct{ conn *ExperimentalConnection }

func (g *IdleShutdownGate) expire() {
	if !g.committed && g.owner != nil && !time.Now().Before(g.deadline) {
		g.owner = nil
	}
}

// Enter returns a release function to hold until all effects of this work
// have completed, even if its requesting socket goes away.
func (g *IdleShutdownGate) Enter() (func(), error) {
	if g == nil {
		return func() {}, nil
	}
	g.mu.Lock()
	defer g.mu.Unlock()
	g.expire()
	if g.owner != nil {
		return nil, errors.New("daemon replacement admission fenced; retry after reconnect")
	}
	g.work++
	return func() { g.mu.Lock(); g.work--; g.mu.Unlock() }, nil
}

func (g *IdleShutdownGate) prepare(owner *shutdownOwner, request string) *string {
	g.mu.Lock()
	defer g.mu.Unlock()
	g.expire()
	if g.committed {
		return nil
	}
	if g.owner != nil {
		if g.owner == owner && request == g.request {
			token := g.token
			return &token
		}
		return nil
	}
	if g.work != 0 || g.Idle == nil || !g.Idle() {
		return nil
	}
	token, err := wireuuid.New()
	if err != nil {
		return nil
	}
	g.owner, g.request, g.token = owner, request, token
	g.deadline = time.Now().Add(5 * time.Second)
	return &token
}

func (g *IdleShutdownGate) commit(owner *shutdownOwner, token string) bool {
	g.mu.Lock()
	defer g.mu.Unlock()
	g.expire()
	if g.owner != owner || g.token != token {
		return false
	}
	if g.committed {
		return true
	}
	if g.work != 0 || !g.Idle() {
		g.owner = nil
		return false
	}
	// No new work can enter while the writer sends the acknowledgement.
	g.committed = true
	return true
}

func (g *IdleShutdownGate) release(owner *shutdownOwner, token string) {
	if g == nil {
		return
	}
	g.mu.Lock()
	defer g.mu.Unlock()
	if !g.committed && g.owner == owner && (token == "" || token == g.token) {
		g.owner = nil
	}
}
