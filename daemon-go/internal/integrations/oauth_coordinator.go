package integrations

import (
	"context"
	"errors"
	"sync"
)

// OAuthCoordinator owns background authorization jobs. Authorize must return
// private credential bytes; Complete persists them and updates settings.
// Notify broadcasts the current snapshot to every subscriber after either
// success or failure. No callback may log credential bytes.
type OAuthCoordinator struct {
	Authorize func(context.Context, string) ([]byte, error)
	Complete  func(context.Context, string, []byte) error
	Notify    func()
	OnError   func(string, error)
	mu        sync.Mutex
	inflight  map[string]bool
	closed    bool
	cancel    context.CancelFunc
	wg        sync.WaitGroup
	ctx       context.Context
}

func NewOAuthCoordinator(parent context.Context, authorize func(context.Context, string) ([]byte, error), complete func(context.Context, string, []byte) error, notify func(), onError func(string, error)) (*OAuthCoordinator, error) {
	if parent == nil || authorize == nil || complete == nil || notify == nil {
		return nil, errors.New("integration authorization owner is not initialized")
	}
	ctx, cancel := context.WithCancel(parent)
	return &OAuthCoordinator{Authorize: authorize, Complete: complete, Notify: notify, OnError: onError, inflight: map[string]bool{}, ctx: ctx, cancel: cancel}, nil
}

// Begin returns immediately and deduplicates a pending job by integration ID.
func (c *OAuthCoordinator) Begin(id string) error {
	if c == nil {
		return errors.New("integration authorization owner is not initialized")
	}
	c.mu.Lock()
	if c.closed || c.ctx.Err() != nil {
		c.mu.Unlock()
		return errors.New("integration authorization owner is stopped")
	}
	if c.inflight[id] {
		c.mu.Unlock()
		return nil
	}
	c.inflight[id] = true
	c.wg.Add(1)
	c.mu.Unlock()
	go func() {
		defer c.wg.Done()
		credential, err := c.Authorize(c.ctx, id)
		if err == nil && c.ctx.Err() == nil {
			err = c.Complete(c.ctx, id, credential)
		}
		c.mu.Lock()
		delete(c.inflight, id)
		stopped := c.closed || c.ctx.Err() != nil
		c.mu.Unlock()
		if stopped {
			return
		}
		if err != nil && c.OnError != nil {
			c.OnError(id, err)
		}
		c.Notify()
	}()
	return nil
}

// Close cancels jobs and waits for their owned work to stop. Authorize and
// Complete must honor cancellation; it does not erase user credentials.
func (c *OAuthCoordinator) Close() {
	if c == nil {
		return
	}
	c.mu.Lock()
	if !c.closed {
		c.closed = true
		c.cancel()
	}
	c.mu.Unlock()
	c.wg.Wait()
}
