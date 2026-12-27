package storage

import (
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
)

// ProjectlessStore owns the configured projects root. The live directory is
// sent to the platform Trash; only the daemon's internal ZIP is deleted.
type ProjectlessStore struct {
	mu    sync.Mutex
	root  string
	trash func(string) error
}

func NewProjectlessStore(root string) *ProjectlessStore {
	return &ProjectlessStore{root: filepath.Clean(root), trash: trashProjectlessWorkspace}
}

func projectlessDate(value string) bool {
	if len(value) != 10 || value[4] != '-' || value[7] != '-' {
		return false
	}
	for i, c := range []byte(value) {
		if i == 4 || i == 7 {
			continue
		}
		if c < '0' || c > '9' {
			return false
		}
	}
	return true
}
func pathWithin(root, path string) (string, bool) {
	rel, err := filepath.Rel(root, path)
	if err != nil || rel == ".." || strings.HasPrefix(rel, ".."+string(filepath.Separator)) || filepath.IsAbs(rel) {
		return "", false
	}
	return rel, true
}
func containsParentComponent(path string) bool {
	for _, v := range strings.Split(path, string(filepath.Separator)) {
		if v == ".." {
			return true
		}
	}
	return false
}

// workspaceLocation validates modern and dated legacy layouts without
// allowing parent components or the managed roots themselves to be removed.
func (s *ProjectlessStore) workspaceLocation(path string) (base, archive string, err error) {
	if s == nil || !filepath.IsAbs(s.root) || !filepath.IsAbs(path) || containsParentComponent(path) {
		return "", "", errors.New("path is not a projectless workspace")
	}
	root := filepath.Clean(s.root)
	home := filepath.Dir(root)
	path = filepath.Clean(path)
	if root == home || path == root || path == home {
		return "", "", errors.New("path is not a projectless workspace")
	}
	legacyHome := filepath.Join(filepath.Dir(home), ".waku")
	legacy := func(base string) bool {
		rel, ok := pathWithin(base, path)
		if !ok || rel == "." {
			return false
		}
		part := strings.Split(rel, string(filepath.Separator))[0]
		return projectlessDate(part)
	}
	switch {
	case isStrictDescendant(root, path):
		base = root
	case legacy(home):
		base = home
	case isStrictDescendant(filepath.Join(legacyHome, "projects"), path):
		base = filepath.Join(legacyHome, "projects")
	case path != legacyHome && legacy(legacyHome):
		base = legacyHome
	default:
		return "", "", errors.New("path is not a projectless workspace")
	}
	name := filepath.Base(path)
	archives := filepath.Join(home, "archives")
	if date := filepath.Base(filepath.Dir(path)); projectlessDate(date) {
		archives = filepath.Join(archives, date)
	}
	return base, filepath.Join(archives, name+".zip"), nil
}
func isStrictDescendant(base, path string) bool {
	rel, ok := pathWithin(base, path)
	return ok && rel != "."
}

// isProjectlessPath mirrors the protocol's classification, which includes
// managed roots even though RemoveWorkspace refuses to trash the roots.
func (s *ProjectlessStore) isProjectlessPath(path string) bool {
	if s == nil || !filepath.IsAbs(s.root) || !filepath.IsAbs(path) || containsParentComponent(path) {
		return false
	}
	root, path := filepath.Clean(s.root), filepath.Clean(path)
	home := filepath.Dir(root)
	legacy := filepath.Join(filepath.Dir(home), ".waku")
	if _, ok := pathWithin(root, path); ok {
		return true
	}
	if _, ok := pathWithin(filepath.Join(legacy, "projects"), path); ok {
		return true
	}
	for _, base := range []string{home, legacy} {
		rel, ok := pathWithin(base, path)
		if ok && (rel == "." || projectlessDate(strings.Split(rel, string(filepath.Separator))[0])) {
			return true
		}
	}
	return false
}

// IsProjectlessCatalogPath matches Rust Path component comparisons without
// resolving parent components. Deletion keeps the stricter path checks above.
func (s *ProjectlessStore) IsProjectlessCatalogPath(path string) bool {
	if s == nil || !filepath.IsAbs(s.root) || !filepath.IsAbs(path) {
		return false
	}
	components := func(value string) []string {
		volume := filepath.VolumeName(value)
		parts := []string{volume}
		for _, part := range strings.FieldsFunc(value[len(volume):], func(r rune) bool {
			return r == filepath.Separator || (runtime.GOOS == "windows" && r == '/')
		}) {
			if part != "." {
				parts = append(parts, part)
			}
		}
		return parts
	}
	parts := components(path)
	prefix := func(base string) (int, bool) {
		parent := components(base)
		if len(parts) < len(parent) {
			return 0, false
		}
		for i := range parent {
			if parts[i] != parent[i] {
				return 0, false
			}
		}
		return len(parent), true
	}
	if _, ok := prefix(s.root); ok {
		return true
	}
	home := filepath.Dir(s.root)
	legacy := filepath.Join(filepath.Dir(home), ".waku")
	if _, ok := prefix(filepath.Join(legacy, "projects")); ok {
		return true
	}
	for _, base := range []string{home, legacy} {
		if n, ok := prefix(base); ok && (len(parts) == n || projectlessDate(parts[n])) {
			return true
		}
	}
	return false
}

// RemoveWorkspace removes the internal ZIP first, then moves the real live
// directory to Trash. A missing live directory is successful and idempotent.
func (s *ProjectlessStore) RemoveWorkspace(path string) error {
	if s == nil {
		return errors.New("projectless workspace store unavailable")
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	base, archive, err := s.workspaceLocation(path)
	if err != nil {
		return err
	}
	home := filepath.Dir(s.root)
	if err = removeProjectlessArchive(home, archive); err != nil {
		return err
	}
	if err = rejectProjectlessSymlinks(base, path); err != nil {
		if errors.Is(err, fs.ErrNotExist) {
			return nil
		}
		return err
	}
	info, err := os.Lstat(path)
	if errors.Is(err, fs.ErrNotExist) {
		return nil
	}
	if err != nil {
		return err
	}
	if !info.IsDir() || info.Mode()&os.ModeSymlink != 0 {
		return errors.New("projectless task directory must be a real directory")
	}
	if s.trash == nil {
		return errors.New("workspace Trash is unavailable")
	}
	if err = s.trash(path); err != nil {
		return fmt.Errorf("could not trash workspace: %w", err)
	}
	return nil
}
func rejectProjectlessSymlinks(base, path string) error {
	rel, ok := pathWithin(base, path)
	if !ok || rel == "." {
		return errors.New("path is not a projectless workspace")
	}
	current := base
	baseInfo, err := os.Lstat(base)
	if err != nil {
		return err
	}
	if !baseInfo.IsDir() || baseInfo.Mode()&os.ModeSymlink != 0 {
		return errors.New("projectless workspace root must be a real directory")
	}
	for _, part := range strings.Split(rel, string(filepath.Separator)) {
		current = filepath.Join(current, part)
		info, err := os.Lstat(current)
		if err != nil {
			return err
		}
		if info.Mode()&os.ModeSymlink != 0 {
			return errors.New("projectless task directory must be a real directory")
		}
	}
	return nil
}
func removeProjectlessArchive(home, archive string) error {
	rel, ok := pathWithin(home, archive)
	if !ok || rel == "." {
		return errors.New("invalid projectless archive path")
	}
	root, err := os.OpenRoot(home)
	if errors.Is(err, fs.ErrNotExist) {
		return nil
	}
	if err != nil {
		return err
	}
	defer root.Close()
	parts := strings.Split(rel, string(filepath.Separator))
	parent := ""
	for _, part := range parts[:len(parts)-1] {
		parent = filepath.Join(parent, part)
		info, err := root.Lstat(parent)
		if errors.Is(err, fs.ErrNotExist) {
			return nil
		}
		if err != nil {
			return err
		}
		if !info.IsDir() || info.Mode()&os.ModeSymlink != 0 {
			return errors.New("invalid projectless archive directory")
		}
	}
	info, err := root.Lstat(rel)
	if errors.Is(err, fs.ErrNotExist) {
		return nil
	}
	if err != nil {
		return err
	}
	if info.IsDir() {
		return errors.New("projectless archive is not a file")
	}
	if err = root.Remove(rel); err != nil && !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	return nil
}
