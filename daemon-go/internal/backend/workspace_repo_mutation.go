package backend

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
)

func workspaceRepositoryMutation(ctx context.Context, action string, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "cwd", "names", "force", "remote", "paths")
	if err != nil {
		return nil, err
	}
	var cwd string
	if err := requiredWorkspaceString(fields, "cwd", &cwd); err != nil {
		return nil, err
	}
	if err := validRepoCWD(cwd); err != nil {
		return nil, err
	}
	switch action {
	case "fetchRemote":
		var remote string
		if requiredWorkspaceString(fields, "remote", &remote) != nil || remote == "" || strings.HasPrefix(remote, "-") {
			return nil, errors.New("invalid remote")
		}
		err = syncGit(ctx, cwd, "fetch", "--prune", "--", remote)
	case "pruneWorktrees":
		err = syncGit(ctx, cwd, "worktree", "prune")
	case "repairWorktrees":
		args := []string{"worktree", "repair", "--"}
		var paths []*string
		if raw := fields["paths"]; raw != nil && (json.Unmarshal(raw, &paths) != nil || paths == nil) {
			return nil, errors.New("invalid worktree paths")
		}
		for _, path := range paths {
			if path == nil || *path == "" {
				return nil, errors.New("invalid worktree path")
			}
			if info, e := os.Lstat(filepath.Join(*path, ".git")); e == nil && info.Mode().IsRegular() {
				args = append(args, *path)
			}
		}
		if len(args) > 3 {
			if err := syncGit(ctx, cwd, args...); err != nil {
				return nil, err
			}
		}
		err = syncGit(ctx, cwd, "worktree", "repair")
	case "deleteBranches":
		var names []*string
		if json.Unmarshal(fields["names"], &names) != nil || names == nil {
			return nil, errors.New("invalid branch list")
		}
		for _, name := range names {
			if name == nil || strings.ContainsRune(*name, 0) {
				return nil, errors.New("invalid branch name")
			}
		}
		flag := "-d"
		if raw := fields["force"]; raw != nil {
			var force *bool
			if json.Unmarshal(raw, &force) != nil || force == nil {
				return nil, errors.New("invalid branch deletion flag")
			}
			if *force {
				flag = "-D"
			}
		}
		failures := []map[string]string{}
		for _, name := range names {
			result, err := worktreeMutation(ctx, cwd, "branch", flag, "--", *name)
			if err != nil {
				return nil, err
			}
			if result.exitCode != 0 {
				failures = append(failures, map[string]string{"name": *name, "error": branchGitFailure(result).Error()})
			}
		}
		return workspaceResult(map[string]any{"type": "branchDeletions", "failures": failures})
	default:
		return nil, errors.New("unknown repository mutation")
	}
	if err != nil {
		return nil, err
	}
	return workspaceResult(map[string]any{"type": "ack"})
}

func discardWorkspaceFile(ctx context.Context, cwd, path string) error {
	if !filepath.IsLocal(path) || filepath.Clean(path) == "." {
		return errors.New("invalid discard path")
	}
	status, err := gitPanelRaw(ctx, cwd, "--literal-pathspecs", "status", "--porcelain=v1", "--", path)
	if err != nil {
		return err
	}
	if strings.HasPrefix(status, "??") {
		return syncGit(ctx, cwd, "--literal-pathspecs", "clean", "-fd", "--", path)
	}
	prefix, err := branchRequired(ctx, cwd, "rev-parse", "--show-prefix")
	if err != nil {
		return err
	}
	_, blob, err := branchGitResult(ctx, cwd, "cat-file", "-e", "HEAD:"+prefix+filepath.ToSlash(filepath.Clean(path)))
	if err != nil {
		return err
	}
	if blob.exitCode == 0 {
		return syncGit(ctx, cwd, "--literal-pathspecs", "restore", "--source=HEAD", "--staged", "--worktree", "--", path)
	}
	return syncGit(ctx, cwd, "--literal-pathspecs", "rm", "-q", "-f", "--", path)
}

func ignoreWorkspaceFile(ctx context.Context, cwd, path string) error {
	if strings.ContainsAny(path, "\r\n\x00") {
		return errors.New("invalid ignore entry")
	}
	root, err := branchRequired(ctx, cwd, "rev-parse", "--show-toplevel")
	if err != nil {
		return err
	}
	file := filepath.Join(root, ".gitignore")
	if info, err := os.Lstat(file); err == nil && !info.Mode().IsRegular() {
		return errors.New("expected a regular .gitignore file")
	}
	raw, err := os.ReadFile(file)
	if err != nil && !errors.Is(err, os.ErrNotExist) {
		return err
	}
	for _, line := range strings.Split(string(raw), "\n") {
		if strings.TrimSpace(line) == path {
			return nil
		}
	}
	text := path + "\n"
	if len(raw) > 0 && raw[len(raw)-1] != '\n' {
		text = "\n" + text
	}
	f, err := os.OpenFile(file, os.O_WRONLY|os.O_APPEND|os.O_CREATE, 0644)
	if err != nil {
		return err
	}
	_, err = f.WriteString(text)
	return errors.Join(err, f.Close())
}
