package storage

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

func workspaceSlug(prompt string) string {
	words := strings.FieldsFunc(strings.ToLower(prompt), func(r rune) bool { return !(r >= 'a' && r <= 'z' || r >= '0' && r <= '9') })
	if len(words) == 0 {
		return "new-chat"
	}
	slug := strings.Join(words[:min(6, len(words))], "-")
	return slug[:min(len(slug), 80)]
}

func realDirectory(path string) error {
	info, err := os.Lstat(path)
	if err != nil {
		return err
	}
	if !info.IsDir() || info.Mode()&os.ModeSymlink != 0 {
		return errors.New("projectless task directory must be a real directory")
	}
	return nil
}

func ensureWorkspaceDirectory(base, path string) error {
	rel, ok := pathWithin(base, path)
	if !ok || !filepath.IsAbs(base) {
		return errors.New("invalid projectless workspace directory")
	}
	if err := os.MkdirAll(base, 0700); err != nil {
		return err
	}
	if err := realDirectory(base); err != nil {
		return err
	}
	current := base
	for _, part := range strings.Split(rel, string(os.PathSeparator)) {
		current = filepath.Join(current, part)
		if err := os.Mkdir(current, 0700); err != nil && !errors.Is(err, os.ErrExist) {
			return err
		}
		if err := realDirectory(current); err != nil {
			return err
		}
	}
	return nil
}

func (s *ProjectlessStore) CreateWorkspace(prompt string) (string, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.allocateWorkspace(time.Now().Format(time.DateOnly), workspaceSlug(prompt), "")
}

func (s *ProjectlessStore) allocateWorkspace(date, slug, source string) (string, error) {
	dir := filepath.Join(s.root, date)
	if err := ensureWorkspaceDirectory(filepath.Dir(s.root), dir); err != nil {
		return "", err
	}
	for i := 1; i <= 105; i++ {
		name := slug
		switch {
		case i > 100:
			if source != "" {
				return "", errors.New("unable to allocate a legacy workspace destination")
			}
			id, err := wireuuid.New()
			if err != nil {
				return "", err
			}
			name += "-" + id
		case i > 1:
			name += fmt.Sprintf("-%d", i)
		}
		path := filepath.Join(dir, name)
		// A captured workspace still owns its name until restored or removed.
		_, archive, err := s.workspaceLocation(path)
		if err != nil {
			return "", err
		}
		if _, err := os.Lstat(archive); err == nil {
			continue
		} else if !errors.Is(err, os.ErrNotExist) {
			return "", err
		}
		if source != "" {
			if _, err := os.Lstat(path); err == nil {
				continue
			} else if !errors.Is(err, os.ErrNotExist) {
				return "", err
			}
			err = os.Rename(source, path)
		} else {
			err = os.Mkdir(path, 0700)
		}
		if err == nil {
			return path, nil
		}
		if !errors.Is(err, os.ErrExist) {
			return "", err
		}
		if err := realDirectory(path); err != nil {
			return "", err
		}
	}
	return "", errors.New("unable to create a unique projectless task directory")
}

func (s *ProjectlessStore) MigrateWorkspace(path string) (string, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	home := filepath.Dir(s.root)
	if !filepath.IsAbs(path) || containsParentComponent(path) {
		return "", errors.New("invalid legacy workspace path")
	}
	path = filepath.Clean(path)
	if path == home {
		return s.allocateWorkspace(time.Now().Format(time.DateOnly), "new-chat", "")
	}
	if isStrictDescendant(s.root, path) {
		if err := rejectProjectlessSymlinks(s.root, path); err != nil {
			return "", err
		}
		if err := realDirectory(path); err != nil {
			return "", err
		}
		return path, nil
	}
	date := filepath.Base(filepath.Dir(path))
	if !projectlessDate(date) || filepath.Dir(filepath.Dir(path)) != home {
		return "", errors.New("path is not a dated legacy projectless workspace")
	}
	if err := rejectProjectlessSymlinks(home, path); err != nil {
		return "", err
	}
	if err := realDirectory(path); err != nil {
		return "", err
	}
	return s.allocateWorkspace(date, filepath.Base(path), path)
}
