package storage

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"sync"
	"sync/atomic"
	"unicode/utf8"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

const maxScratchEntries = 64

type ScratchEntry struct {
	Name string `json:"name"`
	Path string `json:"path"`
}

type ScratchStore struct {
	root         string
	live         *LiveSessions
	mu           sync.Mutex
	sweepRunning atomic.Bool
}

func NewScratchStore(dataDir string, live *LiveSessions) *ScratchStore {
	return &ScratchStore{root: filepath.Join(dataDir, "scratch"), live: live}
}

// scratchOwner resolves side chats to their root under a single catalog lock.
func (s *LiveSessions) scratchOwner(key string) (string, error) {
	id, err := wireuuid.Normalize(key)
	if err != nil {
		return "", err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	for i := 0; i < 32; i++ {
		session := s.sessions[id]
		if session == nil {
			return "", fmt.Errorf("unknown task %s", id)
		}
		raw := bytes.TrimSpace(session["side_chat_of"])
		if len(raw) > 0 && !bytes.Equal(raw, []byte("null")) {
			var parent string
			if json.Unmarshal(raw, &parent) != nil {
				return "", errors.New("invalid side-chat parent")
			}
			id, err = wireuuid.Normalize(parent)
			if err != nil {
				return "", err
			}
			continue
		}
		archived := bytes.TrimSpace(session["archived_at"])
		if len(archived) > 0 && !bytes.Equal(archived, []byte("null")) {
			return "", fmt.Errorf("task %s is archived", id)
		}
		return id, nil
	}
	return "", fmt.Errorf("task %s has a cyclic side-chat ancestry", key)
}
func scratchNameValid(name string) bool {
	if len(name) == 0 || len(name) > 64 || name == "." || name == ".." {
		return false
	}
	for _, c := range []byte(name) {
		if !(c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c >= '0' && c <= '9' || c == '.' || c == '_' || c == '-') {
			return false
		}
	}
	return true
}
func scratchEntries(pool string) []ScratchEntry {
	result := []ScratchEntry{}
	entries, err := os.ReadDir(pool)
	if err != nil {
		return result
	}
	for _, entry := range entries {
		if entry.IsDir() && utf8.ValidString(entry.Name()) {
			result = append(result, ScratchEntry{Name: entry.Name(), Path: filepath.Join(pool, entry.Name())})
		}
	}
	return result
}

// Access returns the owned pool or a named directory; list never creates it.
func (s *ScratchStore) Access(task string, name *string, list bool) (string, []ScratchEntry, error) {
	if s == nil || s.live == nil {
		return "", nil, errors.New("scratch store is unavailable")
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	owner, err := s.live.scratchOwner(task)
	if err != nil {
		return "", nil, err
	}
	pool := filepath.Join(s.root, owner)
	if list {
		return pool, scratchEntries(pool), nil
	}
	path := pool
	if name != nil {
		if !scratchNameValid(*name) {
			return "", nil, fmt.Errorf("invalid scratch name `%s` — use 1–64 of [A-Za-z0-9._-]", *name)
		}
		entries := scratchEntries(pool)
		found := false
		for _, entry := range entries {
			if entry.Name == *name {
				found = true
				break
			}
		}
		if len(entries) >= maxScratchEntries && !found {
			return "", nil, fmt.Errorf("task scratch pool is full (%d entries)", maxScratchEntries)
		}
		path = filepath.Join(pool, *name)
	}
	if err = os.MkdirAll(path, 0755); err != nil {
		return "", nil, fmt.Errorf("could not create scratch directory %s: %w", path, err)
	}
	excludeScratchFromBackup(s.root)
	return path, []ScratchEntry{}, nil
}

// Drop removes only explicitly retired task IDs; callers own lifecycle fencing.
func (s *ScratchStore) Drop(ids []string) error {
	normalized := make([]string, 0, len(ids))
	for _, id := range ids {
		v, err := wireuuid.Normalize(id)
		if err != nil {
			return err
		}
		normalized = append(normalized, v)
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	var first error
	for _, id := range normalized {
		if err := os.RemoveAll(filepath.Join(s.root, id)); err != nil && first == nil {
			first = err
		}
	}
	return first
}

// ScratchFailure reports an OS error while reclaiming a pool.
type ScratchFailure struct {
	Path  string `json:"path"`
	Error string `json:"error"`
}

// Inspect returns an empty path and zero bytes for a missing or archived owner.
func (s *ScratchStore) Inspect(task string) (string, uint64) {
	if s == nil || s.live == nil {
		return "", 0
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	owner, err := s.live.scratchOwner(task)
	if err != nil {
		return "", 0
	}
	path := filepath.Join(s.root, owner)
	return path, scratchDirectorySize(path)
}

// Reclaim re-resolves the task's current owner; clients cannot select a path.
func (s *ScratchStore) Reclaim(task string) (uint64, []ScratchFailure) {
	failures := []ScratchFailure{}
	if s == nil || s.live == nil {
		return 0, failures
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	owner, err := s.live.scratchOwner(task)
	if err != nil {
		return 0, failures
	}
	path := filepath.Join(s.root, owner)
	bytes := scratchDirectorySize(path)
	if err = os.RemoveAll(path); err != nil {
		return 0, append(failures, ScratchFailure{Path: path, Error: err.Error()})
	}
	return bytes, failures
}

// scratchDirectorySize mirrors the daemon's best-effort recursive size scan.
// Directory entries are inspected without following symbolic links.
func scratchDirectorySize(path string) uint64 {
	pending := []string{path}
	var total uint64
	for len(pending) > 0 {
		dir := pending[len(pending)-1]
		pending = pending[:len(pending)-1]
		entries, err := os.ReadDir(dir)
		if err != nil {
			continue
		}
		for _, entry := range entries {
			info, err := entry.Info()
			if err != nil {
				continue
			}
			if info.IsDir() {
				pending = append(pending, filepath.Join(dir, entry.Name()))
			} else {
				total += uint64(info.Size())
			}
		}
	}
	return total
}
