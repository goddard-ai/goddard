package backend

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"math"
	"os"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"time"
)

const branchMetadataLimit = 8 * 1024 * 1024

type branchEntry struct {
	Name                string  `json:"name"`
	CheckedOutElsewhere bool    `json:"checked_out_elsewhere"`
	LastCommitAt        *uint64 `json:"last_commit_at"`
}
type branchMetadata struct {
	Repository    string        `json:"repository"`
	Current       *string       `json:"current"`
	DetachedHead  *string       `json:"detached_head"`
	DefaultBranch *string       `json:"default_branch"`
	RemoteDefault *string       `json:"remote_default"`
	OriginURL     *string       `json:"origin_url"`
	Branches      []branchEntry `json:"branches"`
}
type branchUpstream struct {
	Name   string `json:"name"`
	Ahead  uint64 `json:"ahead"`
	Behind uint64 `json:"behind"`
}
type branchUpstreamSnapshot struct {
	Current      *string         `json:"current"`
	DetachedHead *string         `json:"detached_head"`
	Upstream     *branchUpstream `json:"upstream"`
}
type branchSnapshot struct {
	branchMetadata
	Upstream  *branchUpstream `json:"upstream"`
	Additions uint64          `json:"additions"`
	Deletions uint64          `json:"deletions"`
	CanPull   bool            `json:"can_pull"`
}

func branchGitResult(ctx context.Context, cwd string, args ...string) (string, workspaceGitResult, error) {
	result, err := captureWorkspaceGit(ctx, cwd, -1, branchMetadataLimit, args...)
	return strings.TrimSpace(strings.ToValidUTF8(string(result.stdout), "�")), result, err
}
func branchGit(ctx context.Context, cwd string, args ...string) (string, bool) {
	out, result, err := branchGitResult(ctx, cwd, args...)
	return out, err == nil && result.exitCode == 0
}
func branchGitFailure(result workspaceGitResult) error {
	message := strings.TrimSpace(strings.ToValidUTF8(string(result.stderr), "�"))
	if message == "" {
		message = fmt.Sprintf("git exited with status %d", result.exitCode)
	}
	return errors.New(message)
}
func branchOptional(ctx context.Context, cwd string, args ...string) (*string, error) {
	out, result, err := branchGitResult(ctx, cwd, args...)
	if err != nil {
		return nil, err
	}
	if result.exitCode == 1 {
		return nil, nil
	}
	if result.exitCode != 0 {
		return nil, branchGitFailure(result)
	}
	return &out, nil
}
func branchRequired(ctx context.Context, cwd string, args ...string) (string, error) {
	out, result, err := branchGitResult(ctx, cwd, args...)
	if err != nil {
		return "", err
	}
	if result.exitCode != 0 {
		return "", branchGitFailure(result)
	}
	return out, nil
}
func branchRepository(ctx context.Context, cwd string) (string, bool, error) {
	info, err := os.Stat(cwd)
	if err != nil {
		return "", false, err
	}
	if !info.IsDir() {
		return "", false, errors.New("workspace is not a directory")
	}
	root, result, err := branchGitResult(ctx, cwd, "rev-parse", "--show-toplevel")
	if err != nil {
		return "", false, err
	}
	if result.exitCode != 0 {
		return "", false, nil
	}
	return canonicalBranchPath(root), true, nil
}

func canonicalBranchPath(path string) string {
	absolute, err := filepath.Abs(path)
	if err == nil {
		if resolved, e := filepath.EvalSymlinks(absolute); e == nil {
			return resolved
		}
	}
	return path
}
func branchIdentity(ctx context.Context, cwd string) (*string, *string, error) {
	current, err := branchOptional(ctx, cwd, "branch", "--show-current")
	if err != nil {
		return nil, nil, err
	}
	if current != nil && *current != "" {
		return current, nil, nil
	}
	detached, err := branchRequired(ctx, cwd, "rev-parse", "--short", "HEAD")
	if err != nil {
		return nil, nil, err
	}
	if detached == "" {
		return nil, nil, nil
	}
	return nil, &detached, nil
}

func inspectBranchMetadata(ctx context.Context, cwd string, identityOnly bool) (*branchMetadata, error) {
	repository, exists, err := branchRepository(ctx, cwd)
	if err != nil || !exists {
		return nil, err
	}
	current, detached, err := branchIdentity(ctx, cwd)
	if err != nil {
		return nil, err
	}
	result := &branchMetadata{Repository: repository, Current: current, DetachedHead: detached, Branches: []branchEntry{}}
	if identityOnly {
		return result, nil
	}
	refs, err := branchRequired(ctx, cwd, "for-each-ref", "--format=%(refname:short)%00%(worktreepath)%00%(committerdate:unix)", "refs/heads")
	if err != nil {
		return nil, err
	}
	for _, line := range strings.Split(refs, "\n") {
		fields := strings.Split(line, "\x00")
		if len(fields) == 0 || fields[0] == "" {
			continue
		}
		entry := branchEntry{Name: fields[0]}
		if len(fields) > 1 && fields[1] != "" {
			entry.CheckedOutElsewhere = canonicalBranchPath(fields[1]) != repository
		}
		if len(fields) > 2 {
			if v, err := strconv.ParseUint(fields[2], 10, 64); err == nil {
				entry.LastCommitAt = &v
			}
		}
		result.Branches = append(result.Branches, entry)
	}
	sort.SliceStable(result.Branches, func(i, j int) bool {
		a, b := result.Branches[i], result.Branches[j]
		ac, bc := current != nil && a.Name == *current, current != nil && b.Name == *current
		if ac != bc {
			return ac
		}
		return a.Name < b.Name
	})
	remoteDefault, err := branchOptional(ctx, cwd, "symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD")
	if err != nil {
		return nil, err
	}
	if remoteDefault != nil {
		if value, ok := strings.CutPrefix(*remoteDefault, "origin/"); ok {
			result.RemoteDefault = &value
		}
	}
	if result.RemoteDefault != nil {
		for _, entry := range result.Branches {
			if entry.Name == *result.RemoteDefault {
				value := entry.Name
				result.DefaultBranch = &value
				break
			}
		}
	}
	if result.DefaultBranch == nil {
		result.DefaultBranch = current
	}
	remote, remoteResult, err := branchGitResult(ctx, cwd, "remote", "get-url", "origin")
	if err != nil {
		return nil, err
	}
	if remoteResult.exitCode == 0 && remote != "" {
		result.OriginURL = &remote
	}
	return result, nil
}
func inspectUpstream(ctx context.Context, cwd string) *branchUpstream {
	name, ok := branchGit(ctx, cwd, "rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}")
	if !ok || name == "" {
		return nil
	}
	counts, ok := branchGit(ctx, cwd, "rev-list", "--left-right", "--count", "@{upstream}...HEAD")
	if !ok {
		return nil
	}
	parts := strings.Fields(counts)
	if len(parts) < 2 {
		return nil
	}
	behind, err := strconv.ParseUint(parts[0], 10, 64)
	if err != nil {
		return nil
	}
	ahead, err := strconv.ParseUint(parts[1], 10, 64)
	if err != nil {
		return nil
	}
	return &branchUpstream{Name: name, Ahead: ahead, Behind: behind}
}
func inspectBranchUpstream(ctx context.Context, cwd string) (*branchUpstreamSnapshot, error) {
	_, exists, err := branchRepository(ctx, cwd)
	if err != nil || !exists {
		return nil, err
	}
	current, detached, err := branchIdentity(ctx, cwd)
	if err != nil {
		return nil, err
	}
	return &branchUpstreamSnapshot{Current: current, DetachedHead: detached, Upstream: inspectUpstream(ctx, cwd)}, nil
}
func saturatedAdd(a, b uint64) uint64 {
	if b > math.MaxUint64-a {
		return math.MaxUint64
	}
	return a + b
}
func branchWorktreeCounts(ctx context.Context, root string) (uint64, uint64, error) {
	var added, deleted uint64
	diff, diffResult, err := branchGitResult(ctx, root, "diff", "--numstat", "HEAD", "--")
	if err != nil {
		return 0, 0, err
	}
	if diffResult.exitCode == 0 {
		for _, line := range strings.Split(diff, "\n") {
			fields := strings.SplitN(line, "\t", 3)
			if len(fields) < 2 {
				continue
			}
			a, e1 := strconv.ParseUint(fields[0], 10, 64)
			d, e2 := strconv.ParseUint(fields[1], 10, 64)
			if e1 == nil && e2 == nil {
				added = saturatedAdd(added, a)
				deleted = saturatedAdd(deleted, d)
			}
		}
	}
	if ctx.Err() != nil {
		return 0, 0, ctx.Err()
	}
	raw, ok := runWorkspaceGit(ctx, root, -1, branchMetadataLimit, "ls-files", "--others", "--exclude-standard", "--full-name", "-z", "--")
	if !ok {
		return 0, 0, errors.New("could not list untracked files")
	}
	remaining := uint64(32 * 1024 * 1024)
	seen := 0
	for _, name := range bytes.Split(raw, []byte{0}) {
		if len(name) == 0 {
			continue
		}
		if seen >= 2048 || remaining == 0 {
			break
		}
		seen++
		path := filepath.Join(root, string(name))
		info, err := os.Lstat(path)
		if err != nil {
			continue
		}
		if info.Mode()&os.ModeSymlink != 0 {
			added = saturatedAdd(added, 1)
			continue
		}
		limit := min(remaining, uint64(8*1024*1024))
		if !info.Mode().IsRegular() || uint64(info.Size()) > limit {
			continue
		}
		f, err := os.Open(path)
		if err != nil {
			continue
		}
		data, err := io.ReadAll(io.LimitReader(f, int64(limit)+1))
		_ = f.Close()
		if err != nil {
			continue
		}
		size := uint64(len(data))
		remaining -= min(remaining, size)
		if size > limit || bytes.IndexByte(data[:min(len(data), 8000)], 0) >= 0 || len(data) == 0 {
			continue
		}
		lines := uint64(bytes.Count(data, []byte{'\n'}))
		if data[len(data)-1] != '\n' {
			lines++
		}
		added = saturatedAdd(added, lines)
	}
	return added, deleted, nil
}
func branchCanPull(ctx context.Context, cwd string, upstream *branchUpstream) bool {
	if upstream == nil || upstream.Ahead != 0 || upstream.Behind == 0 {
		return false
	}
	dir, ok := branchGit(ctx, cwd, "rev-parse", "--absolute-git-dir")
	if !ok {
		return false
	}
	for _, state := range []string{"rebase-merge", "rebase-apply", "MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "BISECT_START", "sequencer", "index.lock", "HEAD.lock"} {
		if _, err := os.Stat(filepath.Join(dir, state)); err == nil {
			return false
		}
	}
	status, ok := branchGit(ctx, cwd, "status", "--porcelain=v1", "--untracked-files=all", "--ignore-submodules=none")
	return ok && status == ""
}
func inspectBranches(ctx context.Context, cwd string) (*branchSnapshot, error) {
	metadata, err := inspectBranchMetadata(ctx, cwd, false)
	if err != nil || metadata == nil {
		return nil, err
	}
	upstream := inspectUpstream(ctx, cwd)
	added, deleted, err := branchWorktreeCounts(ctx, metadata.Repository)
	if err != nil {
		return nil, err
	}
	return &branchSnapshot{branchMetadata: *metadata, Upstream: upstream, Additions: added, Deletions: deleted, CanPull: branchCanPull(ctx, cwd, upstream)}, nil
}
func branchContext(ctx context.Context) (context.Context, context.CancelFunc) {
	return context.WithTimeout(ctx, 30*time.Second)
}
