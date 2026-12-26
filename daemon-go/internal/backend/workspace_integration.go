package backend

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"time"
)

func workspaceIntegrationOperation(ctx context.Context, action string, raw json.RawMessage) (json.RawMessage, error) {
	keys := []string{"type", "cwd"}
	if action == "rebaseOnto" {
		keys = append(keys, "base", "onto", "strategy")
	}
	fields, err := exactObject(raw, keys...)
	if err != nil {
		return nil, err
	}
	var cwd string
	if err := requiredWorkspaceString(fields, "cwd", &cwd); err != nil {
		return nil, err
	}
	ctx, cancel := context.WithTimeout(ctx, 2*time.Minute)
	defer cancel()
	if err := requireHistoryRepository(ctx, cwd); err != nil {
		return nil, err
	}
	progress, err := workspaceSyncInProgress(ctx, cwd)
	if err != nil {
		return nil, err
	}
	if action == "abortSync" {
		if progress != "" {
			result, err := mutateWorkspaceGit(ctx, cwd, progress, "--abort")
			if err != nil {
				return nil, err
			}
			if result.exitCode != 0 {
				return nil, branchGitFailure(result)
			}
		}
		return workspaceResult(map[string]any{"type": "ack"})
	}
	var base, strategy string
	var onto *string
	for key, value := range map[string]*string{"base": &base, "strategy": &strategy} {
		if err := requiredWorkspaceString(fields, key, value); err != nil {
			return nil, err
		}
	}
	if value, ok := fields["onto"]; ok && json.Unmarshal(value, &onto) != nil {
		return nil, errors.New("invalid old base revision")
	}
	if strategy != "merge" && strategy != "rebase" {
		return nil, errors.New("invalid integration strategy")
	}
	if progress != "" {
		return workspaceRebaseConflict(ctx, cwd, base, progress)
	}
	baseCommit, err := resolveHistoryCommit(ctx, cwd, "refs/heads/"+base)
	if err != nil {
		return nil, err
	}
	if baseCommit == nil {
		return nil, errors.New("unknown base branch " + base)
	}
	contains, err := workspaceContainsCommit(ctx, cwd, *baseCommit, "HEAD")
	if err != nil {
		return nil, err
	}
	if !contains {
		status, err := gitPanelRaw(ctx, cwd, "status", "--porcelain=v1", "--untracked-files=no")
		if err != nil {
			return nil, err
		}
		if strings.TrimSpace(status) != "" {
			return nil, errors.New("commit or stash your changes before changing the base branch")
		}
		args := []string{"merge", "--no-autostash", "--no-edit", *baseCommit}
		if strategy == "rebase" {
			var upstream *string
			if onto != nil {
				upstream, err = resolveHistoryCommit(ctx, cwd, *onto)
				if err != nil {
					return nil, err
				}
			}
			if upstream == nil {
				upstream, err = gitPanelOptional(ctx, cwd, "merge-base", "HEAD", *baseCommit)
				if err != nil {
					return nil, err
				}
				if upstream == nil || *upstream == "" {
					return nil, errors.New("no common history with the new base")
				}
			}
			args = []string{"rebase", "--no-autostash", "--onto", *baseCommit, *upstream}
		}
		result, err := mutateWorkspaceGit(ctx, cwd, args...)
		if err != nil {
			return nil, err
		}
		if result.exitCode != 0 {
			progress, err := workspaceSyncInProgress(ctx, cwd)
			if err != nil {
				return nil, err
			}
			if progress != "" {
				return workspaceRebaseConflict(ctx, cwd, base, progress)
			}
			return nil, branchGitFailure(result)
		}
	}
	return workspaceResult(map[string]any{"type": "rebase", "outcome": map[string]any{
		"rebased": map[string]string{"base": base},
	}})
}

func workspaceSyncInProgress(ctx context.Context, cwd string) (string, error) {
	dir, err := branchRequired(ctx, cwd, "rev-parse", "--absolute-git-dir")
	if err != nil {
		return "", err
	}
	for _, state := range []struct{ file, operation string }{
		{"rebase-merge", "rebase"}, {"rebase-apply", "rebase"}, {"MERGE_HEAD", "merge"},
	} {
		if _, err := os.Stat(filepath.Join(dir, state.file)); err == nil {
			return state.operation, nil
		} else if !errors.Is(err, os.ErrNotExist) {
			return "", err
		}
	}
	return "", nil
}

func workspaceContainsCommit(ctx context.Context, cwd, ancestor, descendant string) (bool, error) {
	_, result, err := branchGitResult(ctx, cwd, "merge-base", "--is-ancestor", ancestor, descendant)
	if err != nil {
		return false, err
	}
	switch result.exitCode {
	case 0:
		return true, nil
	case 1:
		return false, nil
	default:
		return false, branchGitFailure(result)
	}
}

func workspaceRebaseConflict(ctx context.Context, cwd, base, progress string) (json.RawMessage, error) {
	paths, err := gitPanelRaw(ctx, cwd, "diff", "--name-only", "--diff-filter=U", "-z")
	if err != nil {
		return nil, err
	}
	files := make([]string, 0)
	for _, name := range strings.Split(paths, "\x00") {
		if name != "" {
			files = append(files, name)
		}
	}
	return workspaceResult(map[string]any{"type": "rebase", "outcome": map[string]any{
		"conflict": map[string]any{"base": base, "in_progress": progress, "files": files},
	}})
}
