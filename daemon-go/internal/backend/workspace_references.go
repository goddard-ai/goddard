package backend

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
)

type referenceContext struct {
	project  string
	worktree *string
}

func parseReferenceContext(raw json.RawMessage) (referenceContext, error) {
	var result referenceContext
	fields, err := exactObject(raw, "projectRoot", "worktree")
	if err != nil {
		return result, errors.New("invalid reference context")
	}
	if err := requiredWorkspaceString(fields, "projectRoot", &result.project); err != nil {
		return result, err
	}
	if raw, ok := fields["worktree"]; ok && json.Unmarshal(raw, &result.worktree) != nil {
		return result, errors.New("invalid reference worktree")
	}
	return result, nil
}

func (r referenceContext) workspace() string {
	if r.worktree != nil {
		if info, err := os.Stat(*r.worktree); err == nil && info.IsDir() {
			return *r.worktree
		}
	}
	return r.project
}

// Preserve the citation spelling: Rust PathBuf::join does not collapse parent
// components, which can have different meanings when symlinks are involved.
func referenceJoin(base, relative string) string {
	if filepath.IsAbs(relative) {
		return relative
	}
	if base == "" {
		return relative
	}
	if os.IsPathSeparator(base[len(base)-1]) {
		return base + relative
	}
	return base + string(filepath.Separator) + relative
}

type referenceComponent struct {
	value string
	start int
}

func referenceComponents(path string) (string, bool, []referenceComponent) {
	volume := filepath.VolumeName(path)
	absolute := filepath.IsAbs(path)
	components := []referenceComponent{}
	for i := len(volume); i < len(path); {
		for i < len(path) && os.IsPathSeparator(path[i]) {
			i++
		}
		start := i
		for i < len(path) && !os.IsPathSeparator(path[i]) {
			i++
		}
		if start == i {
			break
		}
		part := path[start:i]
		if part == "." && (absolute || len(components) != 0) {
			continue
		}
		components = append(components, referenceComponent{value: part, start: start})
	}
	return volume, absolute, components
}

// Rust compares path components for strip_prefix; in particular, it never
// resolves ".." while comparing a possibly symlinked path.
func referenceStripPrefix(path, prefix string) (string, bool) {
	if prefix == "" {
		return path, true
	}
	vol, abs, parts := referenceComponents(path)
	baseVol, baseAbs, base := referenceComponents(prefix)
	if vol != baseVol || abs != baseAbs || len(base) > len(parts) {
		return "", false
	}
	for i := range base {
		if base[i].value != parts[i].value {
			return "", false
		}
	}
	if len(base) == len(parts) {
		return "", true
	}
	return path[parts[len(base)].start:], true
}

func referenceExists(path string) bool { _, err := os.Stat(path); return err == nil }

// filepath.Dir cleans parent components, which changes the directory reached
// by Git when an earlier component is a symlink.
func referenceParent(path string) (string, bool) {
	volume := filepath.VolumeName(path)
	end := len(path)
	for end > len(volume)+1 && os.IsPathSeparator(path[end-1]) {
		end--
	}
	if end == len(volume)+1 && os.IsPathSeparator(path[len(volume)]) {
		return "", false
	}
	for i := end - 1; i >= len(volume); i-- {
		if os.IsPathSeparator(path[i]) {
			if i == len(volume) {
				return path[:i+1], true
			}
			return path[:i], true
		}
	}
	return "", false
}

func (r referenceContext) file(ctx context.Context, path string) string {
	workspace := r.workspace()
	if !filepath.IsAbs(path) {
		return referenceJoin(workspace, path)
	}
	original := r.project
	if r.worktree != nil {
		original = *r.worktree
	}
	relative, ok := referenceStripPrefix(path, original)
	if !ok {
		relative, ok = referenceStripPrefix(path, r.project)
	}
	if ok {
		preferred := referenceJoin(workspace, relative)
		if referenceExists(preferred) || !referenceExists(path) {
			return preferred
		}
	}
	parent, hasParent := referenceParent(path)
	if !hasParent {
		return path
	}
	root, ok, _ := repoGit(ctx, parent, "rev-parse", "--show-toplevel")
	if ok {
		canonical, err := filepath.EvalSymlinks(path)
		if err != nil {
			canonical = path
		}
		if relative, ok := referenceStripPrefix(canonical, strings.TrimSpace(root)); ok {
			preferred := referenceJoin(workspace, relative)
			if referenceExists(preferred) {
				return preferred
			}
		}
	}
	return path
}
