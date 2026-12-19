package backend

import (
	"context"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"unicode/utf8"
)

type directorySearchEntry struct {
	path       string
	depth      uint64
	repository bool
}

func searchWorkspaceDirectories(ctx context.Context, roots []string, maxDepth, cap uint64) []string {
	roots = append([]string(nil), roots...)
	sort.SliceStable(roots, func(i, j int) bool { return workspacePathLess(roots[i], roots[j]) })
	skip := map[string]bool{"node_modules": true, "target": true, "dist": true, "build": true, "out": true, "vendor": true, "__pycache__": true, "Library": true, "Applications": true, "Movies": true, "Music": true, "Pictures": true, "Public": true}
	found := make([]directorySearchEntry, 0)
	walked := make([]string, 0)
	var visit func(string, uint64)
	visit = func(directory string, depth uint64) {
		if depth > maxDepth || uint64(len(found)) >= cap || ctx.Err() != nil {
			return
		}
		f, err := os.Open(directory)
		if err != nil {
			return
		}
		defer f.Close()
		for uint64(len(found)) < cap && ctx.Err() == nil {
			entries, readErr := f.ReadDir(128)
			for _, entry := range entries {
				if uint64(len(found)) >= cap || ctx.Err() != nil {
					break
				}
				name := entry.Name()
				if !utf8.ValidString(name) || strings.HasPrefix(name, ".") || skip[name] {
					continue
				}
				path := workspaceJoin(directory, name)
				if !entry.IsDir() {
					if entry.Type()&os.ModeSymlink == 0 {
						continue
					}
					info, err := os.Stat(path)
					if err != nil || !info.IsDir() {
						continue
					}
				}
				_, err := os.Stat(workspaceJoin(path, ".git"))
				found = append(found, directorySearchEntry{path, depth, err == nil})
				visit(path, depth+1)
			}
			if readErr != nil {
				break
			}
		}
	}
	for _, root := range roots {
		if uint64(len(found)) >= cap || ctx.Err() != nil {
			break
		}
		key := workspacePathKey(root)
		covered := false
		for _, prior := range walked {
			if key == prior || prior == "" || strings.HasPrefix(key, strings.TrimSuffix(prior, string(filepath.Separator))+string(filepath.Separator)) {
				covered = true
				break
			}
		}
		if covered {
			continue
		}
		info, err := os.Stat(root)
		if err == nil && info.IsDir() {
			visit(root, 1)
			walked = append(walked, key)
		}
	}
	sort.Slice(found, func(i, j int) bool {
		a, b := found[i], found[j]
		if a.repository != b.repository {
			return a.repository
		}
		if a.depth != b.depth {
			return a.depth < b.depth
		}
		return workspacePathLess(a.path, b.path)
	})
	paths := make([]string, 0, len(found))
	for _, entry := range found {
		paths = append(paths, entry.path)
	}
	return paths
}

// Rust orders paths by components, so a component that is a prefix sorts
// before its longer neighbor even when the next separator sorts later.
func workspacePathLess(a, b string) bool {
	aParts := strings.Split(workspacePathKey(a), string(filepath.Separator))
	bParts := strings.Split(workspacePathKey(b), string(filepath.Separator))
	for i := 0; i < len(aParts) && i < len(bParts); i++ {
		if aParts[i] != bParts[i] {
			return aParts[i] < bParts[i]
		}
	}
	return len(aParts) < len(bParts)
}
