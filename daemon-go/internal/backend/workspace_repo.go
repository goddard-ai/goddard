package backend

import (
	"context"
	"errors"
	"os"
	"strconv"
	"strings"
	"time"
)

type repoWorktree struct {
	Path         string  `json:"path"`
	Head         string  `json:"head"`
	Branch       *string `json:"branch,omitempty"`
	IsMain       bool    `json:"isMain"`
	DirtyFiles   *uint64 `json:"dirtyFiles,omitempty"`
	Ahead        *uint64 `json:"ahead,omitempty"`
	Behind       *uint64 `json:"behind,omitempty"`
	LastCommitAt *uint64 `json:"lastCommitAt,omitempty"`
}
type repoBranch struct {
	Name              string  `json:"name"`
	Remote            *string `json:"remote,omitempty"`
	SHA               string  `json:"sha"`
	Upstream          *string `json:"upstream,omitempty"`
	Ahead             *uint64 `json:"ahead,omitempty"`
	Behind            *uint64 `json:"behind,omitempty"`
	LastCommitAt      *uint64 `json:"lastCommitAt,omitempty"`
	LastCommitSubject *string `json:"lastCommitSubject,omitempty"`
	CheckedOutIn      *string `json:"checkedOutIn,omitempty"`
}

func repoGitRaw(ctx context.Context, cwd string, args ...string) (string, bool, error) {
	call, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	result, err := captureWorkspaceGit(call, cwd, -1, branchMetadataLimit, args...)
	if err != nil {
		return "", false, err
	}
	return strings.ToValidUTF8(string(result.stdout), "�"), result.exitCode == 0, nil
}
func repoGit(ctx context.Context, cwd string, args ...string) (string, bool, error) {
	out, ok, err := repoGitRaw(ctx, cwd, args...)
	return strings.TrimSpace(out), ok, err
}
func validRepoCWD(cwd string) error {
	info, err := os.Stat(cwd)
	if err != nil {
		return err
	}
	if !info.IsDir() {
		return errors.New("workspace is not a directory")
	}
	return nil
}
func gitCommonDir(ctx context.Context, cwd string) (*string, error) {
	if err := validRepoCWD(cwd); err != nil {
		return nil, err
	}
	out, ok, err := repoGit(ctx, cwd, "rev-parse", "--path-format=absolute", "--git-common-dir")
	if err != nil || !ok {
		return nil, err
	}
	dir := canonicalBranchPath(out)
	return &dir, nil
}
func trackingCounts(track string) (*uint64, *uint64) {
	if !strings.HasPrefix(track, "[") || !strings.HasSuffix(track, "]") {
		zero := uint64(0)
		return &zero, &zero
	}
	var ahead, behind *uint64
	for _, token := range strings.Split(track[1:len(track)-1], ",") {
		token = strings.TrimSpace(token)
		if value, ok := strings.CutPrefix(token, "ahead "); ok {
			if n, err := strconv.ParseUint(value, 10, 64); err == nil {
				ahead = &n
			}
		}
		if value, ok := strings.CutPrefix(token, "behind "); ok {
			if n, err := strconv.ParseUint(value, 10, 64); err == nil {
				behind = &n
			}
		}
	}
	if ahead == nil && behind == nil {
		return nil, nil
	}
	zero := uint64(0)
	if ahead == nil {
		ahead = &zero
	}
	if behind == nil {
		behind = &zero
	}
	return ahead, behind
}
func listRepoBranches(ctx context.Context, cwd string) (*[]repoBranch, error) {
	if err := validRepoCWD(cwd); err != nil {
		return nil, err
	}
	const format = "%(refname)%00%(objectname)%00%(upstream:short)%00%(upstream:track)%00%(committerdate:unix)%00%(subject)%00%(worktreepath)"
	out, ok, err := repoGitRaw(ctx, cwd, "for-each-ref", "--format="+format, "refs/heads", "refs/remotes")
	if err != nil || !ok {
		return nil, err
	}
	entries := make([]repoBranch, 0)
	for _, line := range strings.Split(out, "\n") {
		fields := strings.Split(line, "\x00")
		if len(fields) < 7 {
			continue
		}
		var entry repoBranch
		if name, ok := strings.CutPrefix(fields[0], "refs/heads/"); ok {
			entry.Name = name
		} else if ref, ok := strings.CutPrefix(fields[0], "refs/remotes/"); ok {
			remote, name, ok := strings.Cut(ref, "/")
			if !ok || name == "HEAD" {
				continue
			}
			entry.Name = name
			entry.Remote = &remote
		} else {
			continue
		}
		entry.SHA = fields[1]
		if fields[2] != "" {
			entry.Upstream = &fields[2]
			entry.Ahead, entry.Behind = trackingCounts(fields[3])
		}
		if n, err := strconv.ParseUint(fields[4], 10, 64); err == nil {
			entry.LastCommitAt = &n
		}
		if fields[5] != "" {
			entry.LastCommitSubject = &fields[5]
		}
		if fields[6] != "" {
			entry.CheckedOutIn = &fields[6]
		}
		entries = append(entries, entry)
	}
	return &entries, nil
}
func listRepoWorktrees(ctx context.Context, cwd string, skipStatus bool) (*[]repoWorktree, error) {
	if err := validRepoCWD(cwd); err != nil {
		return nil, err
	}
	out, ok, err := repoGitRaw(ctx, cwd, "worktree", "list", "--porcelain")
	if err != nil || !ok {
		return nil, err
	}
	type row struct {
		repoWorktree
		bare bool
	}
	rows := make([]row, 0)
	var current *row
	for _, line := range strings.Split(out, "\n") {
		if path, ok := strings.CutPrefix(line, "worktree "); ok {
			if current != nil {
				rows = append(rows, *current)
			}
			current = &row{repoWorktree: repoWorktree{Path: strings.TrimSpace(path)}}
			continue
		}
		if current == nil {
			continue
		}
		if head, ok := strings.CutPrefix(line, "HEAD "); ok {
			current.Head = strings.TrimSpace(head)
		} else if ref, ok := strings.CutPrefix(line, "branch "); ok {
			ref = strings.TrimSpace(ref)
			ref = strings.TrimPrefix(ref, "refs/heads/")
			current.Branch = &ref
		} else if strings.TrimSpace(line) == "bare" {
			current.bare = true
		}
	}
	if current != nil {
		rows = append(rows, *current)
	}
	entries := make([]repoWorktree, 0, len(rows))
	for index, row := range rows {
		entry := row.repoWorktree
		entry.IsMain = index == 0
		if !skipStatus && !row.bare {
			if status, ok, _ := repoGit(ctx, entry.Path, "status", "--porcelain=v1", "--branch"); ok {
				lines := strings.Split(status, "\n")
				header := lines[0]
				if strings.Contains(header, "...") {
					track := ""
					if _, tail, ok := strings.Cut(header, "["); ok {
						if inside, _, found := strings.Cut(tail, "]"); found {
							track = "[" + inside + "]"
						}
					}
					entry.Ahead, entry.Behind = trackingCounts(track)
				}
				var count uint64
				for _, line := range lines[1:] {
					if line != "" {
						count++
					}
				}
				entry.DirtyFiles = &count
			}
			if date, ok, _ := repoGit(ctx, entry.Path, "log", "-1", "--format=%ct"); ok {
				if n, err := strconv.ParseUint(date, 10, 64); err == nil {
					entry.LastCommitAt = &n
				}
			}
		}
		entries = append(entries, entry)
	}
	return &entries, nil
}
