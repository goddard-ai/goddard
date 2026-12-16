package storage

import (
	"errors"
	"sort"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// WithTaskResourceRemoval fences managed resource operations and new local
// attachments through a task deletion commit. A failed commit leaves the
// owners usable. On success their local streams are detached and resource
// authority is retired; durable removal markers still require broker cleanup.
// commit must not call back into this manager or its attachments.
func (m *StableRuntimeManager) WithTaskResourceRemoval(tasks []string, commit func() error) error {
	if m == nil || commit == nil {
		return errors.New("resource removal gate is unavailable")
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
	m.mu.Lock()
	owners := make(map[string]*ManagedStableAttachment, len(ids))
	for _, id := range ids {
		owners[id] = m.attachments[id]
	}
	m.mu.Unlock()
	for _, id := range ids {
		if a := owners[id]; a != nil {
			a.mu.Lock()
		}
	}
	defer func() {
		for i := len(ids) - 1; i >= 0; i-- {
			if a := owners[ids[i]]; a != nil {
				a.mu.Unlock()
			}
		}
	}()
	m.mu.Lock()
	for _, id := range ids {
		if m.attachments[id] != owners[id] {
			m.mu.Unlock()
			return errors.New("resource owner changed during removal")
		}
	}
	if err := commit(); err != nil {
		m.mu.Unlock()
		return err
	}
	for _, id := range ids {
		if a := owners[id]; a != nil {
			a.resourceRetired = true
			a.closed = true
			if a.ingress != nil {
				a.ingress.cancel()
			}
			for waiter := range a.waiters {
				waiter.cancel()
			}
			delete(m.attachments, id)
		}
	}
	m.mu.Unlock()
	for _, id := range ids {
		if a := owners[id]; a != nil && a.stream != nil {
			_ = a.stream.Close()
		}
	}
	return nil
}
