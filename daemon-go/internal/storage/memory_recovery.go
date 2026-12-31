package storage

import (
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"sync"
	"sync/atomic"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// MemoryRecovery owns the Rust memory guard's durable pause ledger for
// the lifetime of the data directory owner. A daemon replacement is not
// evidence that a human reviewed a paused task.
type MemoryRecovery struct {
	critical atomic.Bool
	mu       sync.RWMutex
	path     string
	entries  map[string]map[string]json.RawMessage
}

func OpenMemoryRecovery(root string) (*MemoryRecovery, error) {
	dir := filepath.Join(root, "memory-guard")
	m := &MemoryRecovery{path: filepath.Join(dir, "recovery.json")}
	for _, path := range []string{dir, m.path} {
		info, err := os.Lstat(path)
		if errors.Is(err, os.ErrNotExist) {
			return m, nil
		}
		if err != nil {
			return nil, err
		}
		if path == dir && !info.IsDir() || path == m.path && !info.Mode().IsRegular() {
			return nil, errors.New("invalid memory recovery path")
		}
	}
	data, err := os.ReadFile(m.path)
	if err != nil {
		return nil, err
	}
	invalid := errors.New("invalid memory recovery ledger")
	var entries map[string]map[string]json.RawMessage
	if json.Unmarshal(data, &entries) != nil || entries == nil {
		return nil, invalid
	}
	m.entries = make(map[string]map[string]json.RawMessage, len(entries))
	for key, row := range entries {
		task, err := wireuuid.Normalize(key)
		if err != nil || m.entries[task] != nil {
			return nil, invalid
		}
		for _, field := range []string{"paused", "restarted"} {
			if v := string(row[field]); v != "true" && v != "false" {
				return nil, invalid
			}
		}
		m.entries[task] = row
	}
	return m, nil
}

func (m *MemoryRecovery) CheckAdmission(task string) error {
	if m == nil {
		return nil
	}
	if m.critical.Load() {
		return errors.New("new work is held while host memory pressure is critical")
	}
	id, err := wireuuid.Normalize(task)
	if err != nil {
		return err
	}
	m.mu.RLock()
	defer m.mu.RUnlock()
	if string(m.entries[id]["paused"]) == "true" {
		return errors.New("task paused by the memory guard; continue it explicitly after reviewing its interrupted work")
	}
	return nil
}

// UserResume clears only the selected pause. Keep the restart budget and
// any newer ledger fields intact when switching back to the Rust daemon.
func (m *MemoryRecovery) UserResume(task string) error {
	if m == nil {
		return nil
	}
	id, err := wireuuid.Normalize(task)
	if err != nil {
		return err
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	row := m.entries[id]
	if string(row["paused"]) != "true" {
		return nil
	}
	row["paused"] = json.RawMessage("false")
	if err = m.save(); err != nil {
		row["paused"] = json.RawMessage("true")
		return err
	}
	return nil
}

func (m *MemoryRecovery) save() error {
	data, err := json.Marshal(m.entries)
	if err != nil {
		return err
	}
	f, err := os.CreateTemp(filepath.Dir(m.path), ".recovery-")
	if err != nil {
		return err
	}
	defer os.Remove(f.Name())
	if _, err = f.Write(data); err == nil {
		err = f.Sync()
	}
	if err = errors.Join(err, f.Close()); err != nil {
		return err
	}
	return os.Rename(f.Name(), m.path)
}
