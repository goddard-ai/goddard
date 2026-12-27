package storage

import (
	"bytes"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// StartSweep coalesces startup and catalog maintenance requests and runs all
// recursive deletion in the background.
func (s *ScratchStore) StartSweep() {
	if s == nil || s.live == nil || !s.sweepRunning.CompareAndSwap(false, true) {
		return
	}
	go func() { defer s.sweepRunning.Store(false); s.sweep() }()
}

// scratchOwnersLocked follows the same bounded ancestry used by the daemon's
// reconciliation: any non-archived side chat keeps its root task's pool.
func (s *LiveSessions) scratchOwnersLocked() map[string]struct{} {
	parents := make(map[string]string, len(s.sessions))
	active := make([]string, 0, len(s.sessions))
	for id, session := range s.sessions {
		var parent string
		if json.Unmarshal(session["side_chat_of"], &parent) == nil {
			if normalized, err := wireuuid.Normalize(parent); err == nil {
				parents[id] = normalized
			}
		}
		raw := bytes.TrimSpace(session["archived_at"])
		if len(raw) == 0 || bytes.Equal(raw, []byte("null")) {
			active = append(active, id)
		}
	}
	keep := make(map[string]struct{}, len(active))
	for _, id := range active {
		for i := 0; i < 32; i++ {
			parent, ok := parents[id]
			if !ok {
				break
			}
			id = parent
		}
		keep[id] = struct{}{}
	}
	return keep
}

// sweep reconciles scratch against live catalog state. It ignores unknown names
// and symlinks and rechecks ownership immediately before detaching a pool.
func (s *ScratchStore) sweep() {
	if s == nil || s.live == nil {
		return
	}
	entries, err := os.ReadDir(s.root)
	if err != nil {
		return
	}
	s.live.mu.Lock()
	keep := s.live.scratchOwnersLocked()
	s.live.mu.Unlock()
	for _, entry := range entries {
		id, err := wireuuid.Normalize(entry.Name())
		if err != nil || !entry.IsDir() {
			continue
		}
		if _, ok := keep[id]; ok {
			continue
		}
		path := filepath.Join(s.root, entry.Name())
		if len(entry.Name()) == 32 {
			_ = os.RemoveAll(path)
			continue
		}
		_ = s.retirePool(id, path)
	}
}

func (s *ScratchStore) retirePool(id, path string) error {
	random, err := attachmentID()
	if err != nil {
		return err
	}
	staging := filepath.Join(s.root, strings.ReplaceAll(random, "-", ""))
	if err = os.Mkdir(staging, 0755); err != nil {
		return err
	}
	defer os.RemoveAll(staging)
	s.mu.Lock()
	defer s.mu.Unlock()
	s.live.mu.Lock()
	defer s.live.mu.Unlock()
	if _, live := s.live.scratchOwnersLocked()[id]; live {
		return nil
	}
	return os.Rename(path, filepath.Join(staging, "pool"))
}

// Sweeping reports whether a detached scratch cleanup is still running.
func (s *ScratchStore) Sweeping() bool { return s != nil && s.sweepRunning.Load() }
