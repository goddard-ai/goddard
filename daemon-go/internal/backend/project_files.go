package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strings"
	"time"
	"unicode/utf8"
)

const projectFileCap = 50000
const projectOutputLimit = 32 * 1024 * 1024
const projectWalkLimit = 250000

// Reserve daemon capacity for interactive work while bounding file-index Git processes.
var projectGitSlots = make(chan struct{}, 7)

type projectListing struct {
	kind  string
	base  *string
	paths []string
}
type projectFileEntry struct {
	Path  string `json:"path"`
	IsDir bool   `json:"is_dir"`
}

func decodeProjectListing(raw json.RawMessage) (projectListing, error) {
	result := projectListing{kind: "workingTree"}
	if len(raw) == 0 {
		return result, nil
	}
	fields, err := exactObject(raw, "kind", "base_ref", "paths")
	if err != nil {
		return result, err
	}
	if err = requiredWorkspaceString(fields, "kind", &result.kind); err != nil {
		return result, err
	}
	switch result.kind {
	case "workingTree":
	case "baseRef", "baseRefWithUntracked":
		if v, ok := fields["base_ref"]; ok && json.Unmarshal(v, &result.base) != nil {
			return result, errors.New("invalid base ref")
		}
		if result.kind == "baseRefWithUntracked" {
			var paths []json.RawMessage
			if v, ok := fields["paths"]; !ok || json.Unmarshal(v, &paths) != nil || paths == nil {
				return result, errors.New("invalid linked paths")
			}
			for _, path := range paths {
				var s string
				if string(path) == "null" || json.Unmarshal(path, &s) != nil {
					return result, errors.New("invalid linked path")
				}
				result.paths = append(result.paths, s)
			}
		}
	default:
		return result, errors.New("invalid project listing")
	}
	return result, nil
}

// runProjectGit stops at a complete record boundary and reaps the child when
// it reaches the cap. All subprocesses share the caller's ten-second budget.
func runProjectGit(ctx context.Context, root string, records int, args ...string) ([]byte, bool) {
	if records == 0 {
		return []byte{}, true
	}
	select {
	case projectGitSlots <- struct{}{}:
		defer func() { <-projectGitSlots }()
	case <-ctx.Done():
		return nil, false
	}
	args = append([]string{"-C", root}, args...)
	cmd := exec.CommandContext(ctx, "git", args...)
	cmd.Env = append(os.Environ(), "GIT_OPTIONAL_LOCKS=0")
	cmd.Stderr = io.Discard
	cmd.WaitDelay = time.Second
	prepareProjectCommand(cmd)
	out, err := cmd.StdoutPipe()
	if err != nil {
		return nil, false
	}
	if err = cmd.Start(); err != nil {
		return nil, false
	}
	var data []byte
	buf := make([]byte, 32*1024)
	capped := false
	valid := true
	for {
		n, e := out.Read(buf)
		if n > 0 {
			part := buf[:n]
			if records > 0 {
				for i, b := range part {
					if b == 0 {
						records--
						if records == 0 {
							part = part[:i+1]
							capped = true
							break
						}
					}
				}
			}
			if len(data)+len(part) > projectOutputLimit {
				valid = false
				break
			}
			data = append(data, part...)
			if capped {
				break
			}
		}
		if e == io.EOF {
			break
		}
		if e != nil {
			valid = false
			break
		}
	}
	if capped || !valid {
		killProjectCommand(cmd)
	}
	err = cmd.Wait()
	if ctx.Err() != nil || !valid || (!capped && err != nil) || !utf8.Valid(data) {
		return nil, false
	}
	return data, true
}

func gitProjectRecords(ctx context.Context, root string, cap int, args ...string) ([]string, bool) {
	if cap == 0 {
		return []string{}, true
	}
	data, ok := runProjectGit(ctx, root, cap, args...)
	if !ok || (len(data) > 0 && data[len(data)-1] != 0) {
		return nil, false
	}
	if len(data) == 0 {
		return []string{}, true
	}
	return strings.Split(string(data[:len(data)-1]), "\x00"), true
}
func gitWorkingFiles(ctx context.Context, root string, cap int) ([]string, bool) {
	return gitProjectRecords(ctx, root, cap, "ls-files", "--cached", "--others", "--exclude-standard", "-z")
}
func defaultProjectRef(ctx context.Context, root string) (string, bool) {
	output, ok := runProjectGit(ctx, root, -1, "symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD")
	if ok && len(bytes.TrimSpace(output)) > 0 {
		remote := strings.TrimSpace(string(output))
		if local, yes := strings.CutPrefix(remote, "origin/"); yes {
			if _, exists := runProjectGit(ctx, root, -1, "show-ref", "--verify", "--quiet", "refs/heads/"+local); exists {
				return local, true
			}
		}
		return remote, true
	}
	output, ok = runProjectGit(ctx, root, -1, "branch", "--show-current")
	if !ok {
		return "", false
	}
	if branch := strings.TrimSpace(string(output)); branch != "" {
		return branch, true
	}
	if _, ok = runProjectGit(ctx, root, -1, "rev-parse", "--verify", "HEAD"); !ok {
		return "", false
	}
	return "HEAD", true
}
func gitBaseFiles(ctx context.Context, root string, cap int, base *string) ([]string, bool) {
	if cap == 0 {
		return []string{}, true
	}
	reference := ""
	if base != nil {
		reference = strings.TrimSpace(*base)
	}
	if reference == "" {
		var ok bool
		reference, ok = defaultProjectRef(ctx, root)
		if !ok {
			return nil, false
		}
	}
	return gitProjectRecords(ctx, root, cap, "ls-tree", "-r", "--name-only", "-z", reference)
}
func gitLinkedFiles(ctx context.Context, root string, cap int, paths []string) ([]string, bool) {
	found := map[string]bool{}
	for offset := 0; offset < len(paths) && len(found) < cap; offset += 128 {
		end := min(offset+128, len(paths))
		candidates := map[string]bool{}
		for _, p := range paths[offset:end] {
			if p != "" && !strings.ContainsRune(p, 0) {
				candidates[p] = true
			}
		}
		if len(candidates) == 0 {
			continue
		}
		ordered := make([]string, 0, len(candidates))
		for p := range candidates {
			ordered = append(ordered, p)
		}
		sort.Strings(ordered)
		args := []string{"ls-files", "--others", "--exclude-standard", "--full-name", "-z", "--"}
		for _, p := range ordered {
			args = append(args, ":(literal)"+p)
		}
		raw, ok := runProjectGit(ctx, root, -1, args...)
		if !ok {
			return nil, false
		}
		for _, p := range strings.Split(string(raw), "\x00") {
			if candidates[p] {
				found[p] = true
				if len(found) >= cap {
					break
				}
			}
		}
	}
	result := make([]string, 0, len(found))
	for p := range found {
		result = append(result, p)
	}
	sort.Strings(result)
	return result, true
}
func walkedProjectFiles(ctx context.Context, root string, cap int) []string {
	type pending struct {
		dir, prefix string
		depth       int
	}
	stack := []pending{{dir: root}}
	files := make([]string, 0)
	remaining := projectWalkLimit
	skip := map[string]bool{"node_modules": true, "target": true, "dist": true, "build": true, "out": true, "vendor": true, "__pycache__": true}
	for len(stack) > 0 && ctx.Err() == nil {
		item := stack[len(stack)-1]
		stack = stack[:len(stack)-1]
		if item.depth > 8 || len(files) >= cap {
			continue
		}
		f, err := os.Open(item.dir)
		if err != nil {
			continue
		}
		done := false
		for !done && ctx.Err() == nil {
			entries, err := f.ReadDir(128)
			for _, entry := range entries {
				if remaining == 0 || ctx.Err() != nil {
					_ = f.Close()
					return files
				}
				remaining--
				if len(files) >= cap {
					done = true
					break
				}
				name := entry.Name()
				if !utf8.ValidString(name) || strings.HasPrefix(name, ".") || skip[name] {
					continue
				}
				rel := name
				if item.prefix != "" {
					rel = item.prefix + "/" + name
				}
				path := filepath.Join(item.dir, name)
				info, err := os.Stat(path)
				if err != nil {
					continue
				}
				if info.IsDir() {
					stack = append(stack, pending{path, rel, item.depth + 1})
				} else if info.Mode().IsRegular() {
					files = append(files, rel)
				}
			}
			if err != nil {
				done = true
			}
		}
		_ = f.Close()
	}
	return files
}
func listProjectFiles(ctx context.Context, root string, cap int, listing projectListing) []projectFileEntry {
	cap = min(cap, projectFileCap)
	if cap == 0 {
		return []projectFileEntry{}
	}
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	linked := map[string]bool{}
	var files []string
	var ok bool
	switch listing.kind {
	case "baseRef":
		files, ok = gitBaseFiles(ctx, root, cap, listing.base)
	case "baseRefWithUntracked":
		extra, _ := gitLinkedFiles(ctx, root, cap, listing.paths)
		for _, p := range extra {
			linked[p] = true
		}
		files, ok = gitBaseFiles(ctx, root, cap-len(extra), listing.base)
		if !ok {
			files, ok = gitWorkingFiles(ctx, root, cap-len(extra))
		}
		if !ok {
			files = walkedProjectFiles(ctx, root, cap-len(extra))
		}
		filtered := files[:0]
		for _, p := range files {
			if !linked[p] {
				filtered = append(filtered, p)
			}
		}
		files = append(filtered, extra...)
		ok = true
	}
	if !ok {
		files, ok = gitWorkingFiles(ctx, root, cap)
	}
	if !ok {
		files = walkedProjectFiles(ctx, root, cap)
	}
	dirs := map[string]bool{}
	for _, file := range files {
		p := file
		for {
			i := strings.LastIndexByte(p, '/')
			if i < 0 {
				break
			}
			p = p[:i]
			if dirs[p] {
				break
			}
			dirs[p] = true
		}
	}
	result := make([]projectFileEntry, 0, len(dirs)+len(files))
	for dir := range dirs {
		result = append(result, projectFileEntry{dir + "/", true})
	}
	for _, file := range files {
		result = append(result, projectFileEntry{file, false})
	}
	sort.Slice(result, func(i, j int) bool {
		a, b := result[i], result[j]
		al, bl := !a.IsDir && linked[a.Path], !b.IsDir && linked[b.Path]
		if al != bl {
			return al
		}
		ad, bd := strings.Count(a.Path, "/"), strings.Count(b.Path, "/")
		if a.IsDir {
			ad--
		}
		if b.IsDir {
			bd--
		}
		if ad != bd {
			return ad < bd
		}
		return a.Path < b.Path
	})
	if len(result) > cap {
		result = result[:cap]
	}
	return result
}
