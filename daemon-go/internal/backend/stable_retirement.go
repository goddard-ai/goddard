package backend

import (
	"context"
	"encoding/json"
	"errors"
	"sort"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// WithTaskStateSave fences all routes and runtime admissions for the whole
// save. The callback receives current runtime IDs and commits through the
// supplied function, which detaches only cascaded routes after success.
func (b *StableRuntimeBackend) WithTaskStateSave(run func(map[string]string, func([]string, func() error) error) error) error {
	if b == nil || b.Hub == nil || run == nil {
		return errors.New("runtime save coordination is unavailable")
	}
	b.lifecycle.Lock()
	defer b.lifecycle.Unlock()
	b.mu.Lock()
	routes := make(map[string]*stableStopRoute, len(b.routes))
	ids := make([]string, 0, len(b.routes))
	for id, route := range b.routes {
		routes[id] = route
		ids = append(ids, id)
	}
	b.mu.Unlock()
	sort.Strings(ids)
	for _, id := range ids {
		routes[id].mu.Lock()
	}
	defer func() {
		for i := len(ids) - 1; i >= 0; i-- {
			routes[ids[i]].mu.Unlock()
		}
	}()
	b.mu.Lock()
	for _, id := range ids {
		if b.routes[id] != routes[id] {
			b.mu.Unlock()
			return errors.New("daemon runtime changed during save")
		}
	}
	b.mu.Unlock()
	active := make(map[string]string, len(routes))
	for id, route := range routes {
		active[id] = route.runtime
	}
	committed := false
	err := run(active, func(cascaded []string, commit func() error) error {
		if committed || commit == nil {
			return errors.New("invalid task state save commit")
		}
		unique := make(map[string]struct{}, len(cascaded))
		for _, id := range cascaded {
			normalized, err := wireuuid.Normalize(id)
			if err != nil {
				return err
			}
			unique[normalized] = struct{}{}
		}
		removed := make([]string, 0, len(unique))
		for id := range unique {
			removed = append(removed, id)
		}
		sort.Strings(removed)
		if err := b.commitTaskRemoval(removed, commit); err != nil {
			return err
		}
		committed = true
		b.mu.Lock()
		for _, id := range removed {
			route := routes[id]
			if route == nil {
				b.Hub.EndRuntime(id, nil)
				continue
			}
			delete(b.routes, id)
			close(route.retired)
			if route.pump != nil {
				route.pump.cancel()
			}
			b.Hub.EndRuntime(id, &route.runtime)
		}
		b.mu.Unlock()
		for _, id := range removed {
			if route := routes[id]; route != nil {
				if owner, ok := route.owner.(interface{ Close() error }); ok {
					_ = owner.Close()
				}
			}
		}
		return nil
	})
	if err == nil && !committed {
		return errors.New("task state save was not committed")
	}
	return err
}

// RetireRuntimeSet holds start, replacement, and each existing route while
// commit removes the corresponding tasks. A failed commit leaves routes and
// streams intact. The caller must include every descendant and handle the
// remaining daemon services. Rust's stable-driver shutdown also only detaches
// the controller; stopping a host session is a separate explicit operation.
// commit must not call back into the runtime backend.
func (b *StableRuntimeBackend) RetireRuntimeSet(tasks []string, commit func() error) error {
	err := b.retireRuntimeSet(tasks, func() error { return b.commitTaskRemoval(tasks, commit) }, false)
	if err == nil && b.RetireTerminals != nil {
		b.RetireTerminals(tasks, "")
	}
	return err
}

// commitTaskRemoval runs under the route/lifecycle gates. A manager may also
// own an attached runtime without a desktop route, so callers configuring one
// must supply it through Start or ResourceManager.
func (b *StableRuntimeBackend) commitTaskRemoval(tasks []string, commit func() error) error {
	if commit == nil {
		return errors.New("task removal commit is unavailable")
	}
	manager := b.ResourceManager
	if b.Start != nil && b.Start.Manager != nil {
		if manager != nil && manager != b.Start.Manager {
			return errors.New("resource managers disagree")
		}
		manager = b.Start.Manager
	}
	b.mu.Lock()
	for _, task := range tasks {
		id, err := wireuuid.Normalize(task)
		if err != nil {
			b.mu.Unlock()
			return err
		}
		if route := b.routes[id]; route != nil {
			if owner, ok := route.owner.(interface {
				RuntimeManager() *storage.StableRuntimeManager
			}); ok {
				current := owner.RuntimeManager()
				if current == nil || (manager != nil && manager != current) {
					b.mu.Unlock()
					return errors.New("resource managers disagree")
				}
				manager = current
			}
		}
	}
	b.mu.Unlock()
	if manager == nil {
		return commit()
	}
	return manager.WithTaskResourceRemoval(tasks, commit)
}

func (b *StableRuntimeBackend) retireRuntimeSet(tasks []string, commit func() error, notify bool) error {
	return b.retireRuntimeSetMatching(tasks, commit, notify, "")
}

func (b *StableRuntimeBackend) retireRuntimeSetMatching(tasks []string, commit func() error, notify bool, expectedRuntime string) error {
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
		route := b.routes[id]
		if expectedRuntime != "" && (route == nil || route.runtime != expectedRuntime) {
			b.mu.Unlock()
			return nil
		}
		routes[id] = route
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
		if notify {
			b.Hub.Emit(id, r.runtime, transport.DriverEvent{Kind: "processExited", Payload: json.RawMessage("null")}, false)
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
	if workspace != "" && b.RetireTerminals != nil {
		b.RetireTerminals(nil, workspace)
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

func (b *StableRuntimeBackend) removeProject(ctx context.Context, project string) error {
	if b.Sessions == nil {
		return errors.New("session owner is not initialized")
	}
	plan, err := b.Sessions.BeginProjectRemoval(ctx, project)
	if err != nil || plan == nil {
		return err
	}
	ids := plan.IDs()
	if err = b.RetireRuntimeSet(ids, func() error { return b.Sessions.CommitProjectRemoval(ctx, plan) }); err != nil {
		return err
	}
	if b.StopRemovedEmployees != nil {
		b.StopRemovedEmployees(ctx, ids)
	}
	roots := plan.WorkspaceRoots()
	if b.RetireTerminals != nil {
		for _, root := range roots {
			if root != "" {
				b.RetireTerminals(nil, root)
			}
		}
	}
	if b.Projectless != nil && b.Projectless.IsProjectlessCatalogPath(roots[0]) {
		_ = b.Projectless.RemoveWorkspace(roots[0])
	}
	if b.Scratch != nil {
		_ = b.Scratch.Drop(ids)
	}
	if b.Plans != nil {
		_ = b.Plans.Cleanup(ids)
	}
	return nil
}
