package storage

import (
	"errors"
	"io/fs"
	"os"
	"path/filepath"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// PlanDeliveryStore manages only daemon-generated approved-plan copies.
type PlanDeliveryStore struct {
	dataDir string
	live    *LiveSessions
}

func NewPlanDeliveryStore(dataDir string, live *LiveSessions) *PlanDeliveryStore {
	return &PlanDeliveryStore{dataDir: dataDir, live: live}
}

// Cleanup removes generated plan copies for removed tasks, skipping a path if
// any component below the data directory is a symlink. It attempts both copies.
func (s *PlanDeliveryStore) Cleanup(ids []string) error {
	if s == nil {
		return errors.New("plan delivery store is unavailable")
	}
	normalized := make([]string, 0, len(ids))
	for _, id := range ids {
		v, err := wireuuid.Normalize(id)
		if err != nil {
			return err
		}
		normalized = append(normalized, v)
	}
	root, err := os.OpenRoot(s.dataDir)
	if err != nil {
		if errors.Is(err, fs.ErrNotExist) {
			return nil
		}
		return err
	}
	defer root.Close()
	var first error
	for _, id := range normalized {
		for _, components := range [][]string{{"plan-delivery", id}, {"agent", id, "approved-plans"}} {
			if err := removeGeneratedDirectory(root, components); err != nil && !errors.Is(err, fs.ErrNotExist) && first == nil {
				first = err
			}
		}
	}
	return first
}

func removeGeneratedDirectory(root *os.Root, components []string) error {
	// Check every ancestor, including the leaf, before opening the target.
	path := ""
	for _, part := range components {
		path = filepath.Join(path, part)
		info, err := root.Lstat(path)
		if err != nil {
			return err
		}
		if info.Mode()&os.ModeSymlink != 0 {
			return nil
		}
		if !info.IsDir() {
			return errors.New("generated plan path is not a directory")
		}
	}
	parent, err := root.OpenRoot(filepath.Join(components[:len(components)-1]...))
	if err != nil {
		return err
	}
	defer parent.Close()
	target := components[len(components)-1]
	dir, err := parent.OpenRoot(target)
	if err != nil {
		return err
	}
	err = clearGeneratedDirectory(dir)
	closeErr := dir.Close()
	if err != nil {
		return err
	}
	if closeErr != nil {
		return closeErr
	}
	return parent.Remove(target)
}

// clearGeneratedDirectory uses directory-scoped handles so links in generated
// content are removed as links, never traversed outside the selected tree.
func clearGeneratedDirectory(root *os.Root) error {
	dir, err := root.Open(".")
	if err != nil {
		return err
	}
	entries, err := dir.ReadDir(-1)
	closeErr := dir.Close()
	if err != nil {
		return err
	}
	if closeErr != nil {
		return closeErr
	}
	for _, entry := range entries {
		info, err := root.Lstat(entry.Name())
		if errors.Is(err, fs.ErrNotExist) {
			continue
		}
		if err != nil {
			return err
		}
		if info.IsDir() {
			child, err := root.OpenRoot(entry.Name())
			if err != nil {
				return err
			}
			err = clearGeneratedDirectory(child)
			closeErr = child.Close()
			if err != nil {
				return err
			}
			if closeErr != nil {
				return closeErr
			}
		}
		if err = root.Remove(entry.Name()); err != nil && !errors.Is(err, fs.ErrNotExist) {
			return err
		}
	}
	return nil
}

// Sweep reclaims orphaned generated plan copies during daemon startup. The
// caller must load the complete live catalog before starting this operation.
func (s *PlanDeliveryStore) Sweep() error {
	if s == nil || s.live == nil {
		return errors.New("plan delivery store is unavailable")
	}
	root, err := os.OpenRoot(s.dataDir)
	if err != nil {
		if errors.Is(err, fs.ErrNotExist) {
			return nil
		}
		return err
	}
	defer root.Close()
	info, err := root.Lstat("plan-delivery")
	if errors.Is(err, fs.ErrNotExist) {
		return nil
	}
	if err != nil {
		return err
	}
	if info.Mode()&os.ModeSymlink != 0 || !info.IsDir() {
		return nil
	}
	dir, err := root.Open("plan-delivery")
	if err != nil {
		return err
	}
	entries, err := dir.ReadDir(-1)
	closeErr := dir.Close()
	if err != nil {
		return err
	}
	if closeErr != nil {
		return closeErr
	}
	_, sessions := s.live.CatalogSnapshot()
	retained := make(map[string]bool, len(sessions))
	for _, session := range sessions {
		id, err := sessionID(session.Projection)
		if err != nil {
			return err
		}
		retained[id] = true
	}
	ids := []string{}
	seen := map[string]bool{}
	for _, entry := range entries {
		if !strings.ContainsRune(entry.Name(), os.PathSeparator) {
			id, err := wireuuid.Normalize(entry.Name())
			if err == nil && !retained[id] && !seen[id] {
				ids = append(ids, id)
				seen[id] = true
			}
		}
	}
	return s.Cleanup(ids)
}
