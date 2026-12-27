package backend

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"strings"
	"unicode/utf8"
)

func reclaimableName(name string) bool {
	switch name {
	case "node_modules", "target", ".expo", ".next", ".turbo", "dist", "build", "out", "coverage", ".venv", "venv", "__pycache__", "Pods", "DerivedData", ".build", ".gradle", ".goddard-cache", ".waku-cache", "graft":
		return true
	}
	return false
}

type reclaimCandidate struct {
	Path  string `json:"path"`
	Bytes uint64 `json:"bytes"`
}

func workspaceReclaim(ctx context.Context, action string, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "cwd", "paths")
	if err != nil {
		return nil, err
	}
	var cwd string
	if err := requiredWorkspaceString(fields, "cwd", &cwd); err != nil {
		return nil, err
	}
	remove := action == "reclaimPaths"
	var requested []string
	if remove {
		if json.Unmarshal(fields["paths"], &requested) != nil || requested == nil {
			return nil, errors.New("invalid reclaim paths")
		}
	}
	entries := []reclaimCandidate{}
	failures := []map[string]string{}
	var reclaimed uint64
	result := func() (json.RawMessage, error) {
		if ctx.Err() != nil {
			return nil, ctx.Err()
		}
		if remove {
			return workspaceResult(map[string]any{"type": "reclaim", "reclaimed_bytes": reclaimed, "failures": failures})
		}
		return workspaceResult(map[string]any{"type": "reclaimable", "entries": entries})
	}
	// Recompute eligibility even for a previously inspected selection. Use only
	// paths returned by Git for filesystem access, never client-supplied paths.
	root, err := os.OpenRoot(cwd)
	if err != nil {
		return result()
	}
	defer root.Close()
	listing, err := captureWorkspaceGit(ctx, cwd, -1, branchMetadataLimit, "ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "-z")
	if err != nil || listing.exitCode != 0 {
		return result()
	}
	allowed := map[string]string{}
	for item := range strings.SplitSeq(string(listing.stdout), "\x00") {
		rel, dir := strings.CutSuffix(item, "/")
		if !dir || !utf8.ValidString(rel) || !filepath.IsLocal(rel) || !reclaimableName(filepath.Base(rel)) {
			continue
		}
		path := filepath.Join(cwd, rel)
		allowed[path] = rel
		if !remove {
			requested = append(requested, path)
		}
	}
	for _, path := range requested {
		if ctx.Err() != nil {
			return nil, ctx.Err()
		}
		rel, ok := allowed[path]
		if !ok {
			continue
		}
		delete(allowed, path)
		bytes, err := reclaimDirectory(ctx, root, rel, remove)
		if err != nil {
			if remove && !os.IsNotExist(err) {
				failures = append(failures, map[string]string{"path": path, "error": err.Error()})
			}
			continue
		}
		if remove {
			reclaimed += bytes
		} else {
			entries = append(entries, reclaimCandidate{path, bytes})
		}
	}
	return result()
}

// Open each directory relative to its verified parent. Reject a symlink or a
// replacement between lookup and open, including in an intermediate component.
func reclaimDirectory(ctx context.Context, parent *os.Root, relative string, remove bool) (uint64, error) {
	name, rest, more := strings.Cut(relative, "/")
	if name == "" || name == "." || name == ".." {
		return 0, os.ErrInvalid
	}
	info, err := parent.Lstat(name)
	if err != nil {
		return 0, err
	}
	if !info.IsDir() {
		return 0, os.ErrNotExist
	}
	dir, err := parent.OpenRoot(name)
	if err != nil {
		return 0, err
	}
	defer dir.Close()
	current, err := dir.Stat(".")
	if err != nil {
		return 0, err
	}
	if !os.SameFile(info, current) {
		return 0, errors.New("reclaim directory changed")
	}
	if more {
		return reclaimDirectory(ctx, dir, rest, remove)
	}
	stream, err := dir.Open(".")
	if err != nil {
		return 0, err
	}
	defer stream.Close()
	var total uint64
	for {
		names, readErr := stream.Readdirnames(128)
		for _, entry := range names {
			if err := ctx.Err(); err != nil {
				return 0, err
			}
			item, err := dir.Lstat(entry)
			if os.IsNotExist(err) {
				continue
			}
			if err != nil {
				return 0, err
			}
			if item.IsDir() {
				count, err := reclaimDirectory(ctx, dir, entry, remove)
				if err != nil {
					return 0, err
				}
				total += count
			} else {
				total += uint64(item.Size())
				if remove {
					if err := dir.Remove(entry); err != nil {
						return 0, err
					}
				}
			}
		}
		if readErr == io.EOF {
			break
		}
		if readErr != nil {
			return 0, readErr
		}
	}
	if remove {
		current, err := parent.Lstat(name)
		if err != nil || !os.SameFile(info, current) {
			return 0, errors.New("reclaim directory changed")
		}
		if err := parent.Remove(name); err != nil {
			return 0, err
		}
	}
	return total, nil
}
