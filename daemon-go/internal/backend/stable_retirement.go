package backend

import (
	"context"
	"errors"
	"sort"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// RetireRuntimeSet holds start, replacement, and each existing route while
// commit removes the corresponding tasks. A failed commit leaves routes and
// streams intact. The caller must include every descendant and handle the
// remaining daemon services; this operation does not terminate host sessions.
// commit must not call back into the runtime backend.
func (b *StableRuntimeBackend) RetireRuntimeSet(tasks []string, commit func() error) error {
	if b == nil || b.Hub == nil || commit == nil {
		return errors.New("runtime retirement is not initialized")
	}
	unique := make(map[string]struct{}, len(tasks))
	for _, task := range tasks {
		id, err := wireuuid.Normalize(task)
		if err != nil {
			return err
		}
		unique[id] = struct{}{}
	}
	ids := make([]string, 0, len(unique))
	for id := range unique {
		ids = append(ids, id)
	}
	sort.Strings(ids)
	b.lifecycle.Lock()
	defer b.lifecycle.Unlock()
	b.mu.Lock()
	routes := make(map[string]*stableStopRoute, len(ids))
	for _, id := range ids {
		routes[id] = b.routes[id]
	}
	b.mu.Unlock()
	for _, id := range ids {
		if r := routes[id]; r != nil {
			r.mu.Lock()
		}
	}
	defer func() {
		for i := len(ids) - 1; i >= 0; i-- {
			if r := routes[ids[i]]; r != nil {
				r.mu.Unlock()
			}
		}
	}()
	b.mu.Lock()
	for _, id := range ids {
		if b.routes[id] != routes[id] {
			b.mu.Unlock()
			return errors.New("daemon runtime changed during retirement")
		}
	}
	b.mu.Unlock()
	if err := commit(); err != nil {
		return err
	}
	b.mu.Lock()
	for _, id := range ids {
		r := routes[id]
		if r == nil {
			b.Hub.EndRuntime(id, nil)
			continue
		}
		delete(b.routes, id)
		close(r.retired)
		if r.pump != nil {
			r.pump.cancel()
		}
		b.Hub.EndRuntime(id, &r.runtime)
	}
	b.mu.Unlock()
	for _, id := range ids {
		if r := routes[id]; r != nil {
			if owner, ok := r.owner.(interface{ Close() error }); ok {
				_ = owner.Close()
			}
		}
	}
	return nil
}

func (b *StableRuntimeBackend) ensureSessionNotRemoved(task string) error {
	if b.Sessions == nil {
		return nil
	}
	removed, err := b.Sessions.SessionRemoved(task)
	if err != nil {
		return err
	}
	if removed {
		return errors.New("session has been removed")
	}
	return nil
}

// RemoveSessionTreeAndDetachRuntimes commits a task-tree removal while its
// stable routes are fenced. The daemon owner must separately coordinate Boss,
// terminals, projectless workspaces and other task-owned resources.
func (b *StableRuntimeBackend) RemoveSessionTreeAndDetachRuntimes(ctx context.Context, task string) error {
	if b == nil || b.Sessions == nil {
		return errors.New("session owner is not initialized")
	}
	plan, err := b.Sessions.BeginSessionRemoval(ctx, task)
	if err != nil {
		return err
	}
	ids := append(plan.IDs(), task)
	var workspace string
	if err := b.RetireRuntimeSet(ids, func() error {
		var err error
		workspace, err = b.Sessions.CommitSessionRemovalWithProjectless(ctx, plan, b.Projectless)
		return err
	}); err != nil {
		return err
	}
	if workspace != "" {
		_ = b.Projectless.RemoveWorkspace(workspace)
	}
	if b.Scratch != nil {
		_ = b.Scratch.Drop(ids)
	}
	if b.Plans != nil {
		_ = b.Plans.Cleanup(ids)
	}
	return nil
}
