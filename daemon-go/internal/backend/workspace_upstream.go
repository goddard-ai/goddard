package backend

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"strconv"
	"strings"
)

type basePushState struct {
	Upstream *string `json:"upstream"`
	Ahead    *uint64 `json:"ahead"`
	Behind   *uint64 `json:"behind,omitempty"`
}

func (b *WorkspaceFileBackend) workspaceUpstream(ctx context.Context, action string, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "cwd", "base", "strategy", "fast_forward_only", "message", "include_unstaged", "push")
	if err != nil {
		return nil, err
	}
	var cwd, base, strategy string
	if err := requiredWorkspaceString(fields, "cwd", &cwd); err != nil {
		return nil, err
	}
	if action == "pullUpstream" || action == "syncBase" {
		if requiredWorkspaceString(fields, "strategy", &strategy) != nil || (strategy != "rebase" && strategy != "merge") {
			return nil, errors.New("invalid pull strategy")
		}
	}
	release, err := b.lockWorkspaceIntegration(ctx, cwd)
	if err != nil {
		return nil, err
	}
	defer release()
	if action == "commit" || action == "push" {
		if action == "commit" {
			var message string
			var include, push *bool
			if requiredWorkspaceString(fields, "message", &message) != nil || json.Unmarshal(fields["include_unstaged"], &include) != nil || include == nil || json.Unmarshal(fields["push"], &push) != nil || push == nil {
				return nil, errors.New("invalid commit parameters")
			}
			if err := commitCheckout(ctx, cwd, message, *include); err != nil {
				return nil, err
			}
			if !*push {
				return workspaceResult(map[string]any{"type": "ack"})
			}
		}
		if err := pushCheckout(ctx, cwd); err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": "ack"})
	}
	if action == "pullUpstream" {
		var ff *bool
		if v := fields["fast_forward_only"]; v != nil && json.Unmarshal(v, &ff) != nil {
			return nil, errors.New("invalid fast-forward flag")
		}
		outcome, err := pullCheckout(ctx, cwd, strategy, ff != nil && *ff)
		if err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": "pull", "outcome": outcome})
	}
	if requiredWorkspaceString(fields, "base", &base) != nil || base == "" || strings.HasPrefix(base, "-") {
		return nil, errors.New("invalid base branch")
	}
	if _, err := branchRequired(ctx, cwd, "check-ref-format", "refs/heads/"+base); err != nil {
		return nil, err
	}
	state, err := inspectBasePush(ctx, cwd, base)
	if err != nil {
		return nil, err
	}
	switch action {
	case "basePushState":
		return workspaceResult(map[string]any{"type": action, "state": state})
	case "fetchUpstream":
		fetched := false
		if state.Upstream != nil {
			fetched, err = fetchBranchUpstream(ctx, cwd, base)
		}
		if err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": "bool", "value": fetched})
	case "syncBase":
		checkout, err := baseCheckout(ctx, cwd, base)
		if err != nil {
			return nil, err
		}
		if checkout == "" {
			return nil, fmt.Errorf("`%s` is not checked out anywhere — sync it from its own checkout", base)
		}
		outcome, err := pullCheckout(ctx, checkout, strategy, false)
		if err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": action, "checkout": checkout, "outcome": outcome})
	case "pushBase":
		outcome, err := pushBase(ctx, cwd, base, state)
		if err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": action, "outcome": outcome})
	}
	return nil, errors.New("invalid upstream operation")
}

func inspectBasePush(ctx context.Context, cwd, base string) (basePushState, error) {
	var state basePushState
	upstream, err := branchRequired(ctx, cwd, "for-each-ref", "--format=%(upstream)", "refs/heads/"+base)
	if err != nil || upstream == "" {
		return state, err
	}
	name := strings.TrimPrefix(strings.TrimPrefix(upstream, "refs/remotes/"), "refs/heads/")
	state.Upstream = &name
	if counts, ok := branchGit(ctx, cwd, "rev-list", "--left-right", "--count", "refs/heads/"+base+"..."+upstream, "--"); ok {
		if pair := strings.Fields(counts); len(pair) == 2 {
			a, err1 := strconv.ParseUint(pair[0], 10, 64)
			b, err2 := strconv.ParseUint(pair[1], 10, 64)
			if err1 == nil && err2 == nil {
				state.Ahead = &a
				state.Behind = &b
			}
		}
	}
	return state, ctx.Err()
}

func baseCheckout(ctx context.Context, cwd, base string) (string, error) {
	worktrees, err := listRepoWorktrees(ctx, cwd, true)
	if err != nil || worktrees == nil {
		return "", err
	}
	for _, w := range *worktrees {
		if w.Branch != nil && *w.Branch == base {
			return w.Path, nil
		}
	}
	return "", nil
}

func upstreamSource(ctx context.Context, cwd, base string) (string, string, error) {
	remote, ok := branchGit(ctx, cwd, "config", "branch."+base+".remote")
	if !ok {
		remote = "origin"
	}
	merge, _ := branchGit(ctx, cwd, "config", "branch."+base+".merge")
	name, ok := strings.CutPrefix(merge, "refs/heads/")
	if !ok {
		name = base
	}
	if _, err := branchRequired(ctx, cwd, "check-ref-format", "refs/heads/"+name); err != nil {
		return "", "", err
	}
	return remote, name, nil
}

func fetchBranchUpstream(ctx context.Context, cwd, base string) (bool, error) {
	remote, name, err := upstreamSource(ctx, cwd, base)
	if err != nil || remote == "." {
		return false, err
	}
	args := []string{}
	if _, ok := branchGit(ctx, cwd, "config", "core.sshCommand"); !ok {
		args = append(args, "-c", "core.sshCommand=ssh -oBatchMode=yes")
	}
	args = append(args, "fetch", "--", remote, name)
	if err := syncGit(ctx, cwd, args...); err != nil {
		return false, err
	}
	return true, nil
}

func pushBase(ctx context.Context, cwd, base string, state basePushState) (any, error) {
	detail := map[string]string{"base": base}
	if state.Upstream == nil {
		return map[string]any{"noUpstream": detail}, nil
	}
	detail["upstream"] = *state.Upstream
	if state.Ahead != nil && *state.Ahead == 0 {
		return map[string]any{"upToDate": detail}, nil
	}
	checkout, err := baseCheckout(ctx, cwd, base)
	if err != nil {
		return nil, err
	}
	args := []string{"push"}
	if checkout == "" {
		remote, name, err := upstreamSource(ctx, cwd, base)
		if err != nil {
			return nil, err
		}
		checkout = cwd
		args = append(args, "--", remote, "refs/heads/"+base+":refs/heads/"+name)
	}
	result, err := worktreeMutation(ctx, checkout, args...)
	if err != nil {
		return nil, err
	}
	if result.exitCode == 0 {
		return map[string]any{"pushed": detail}, nil
	}
	err = branchGitFailure(result)
	msg := strings.ToLower(err.Error())
	if strings.Contains(msg, "non-fast-forward") || strings.Contains(msg, "fetch first") {
		detail["message"] = err.Error()
		return map[string]any{"rejected": detail}, nil
	}
	return nil, err
}

func pullConflict(ctx context.Context, cwd, state string) (any, error) {
	files, err := gitPanelRaw(ctx, cwd, "diff", "--name-only", "--diff-filter=U", "-z")
	if err != nil {
		return nil, err
	}
	paths := []string{}
	for _, path := range strings.Split(files, "\x00") {
		if path != "" {
			paths = append(paths, path)
		}
	}
	return map[string]any{"conflict": map[string]any{"in_progress": state, "files": paths}}, nil
}

func pullCheckout(ctx context.Context, cwd, strategy string, ff bool) (any, error) {
	if ff {
		if !branchCanPull(ctx, cwd, inspectUpstream(ctx, cwd)) {
			return nil, errors.New("Pull changes is no longer available: the branch must be clean, strictly behind its upstream, and have no Git operation in progress")
		}
		return "clean", syncGit(ctx, cwd, "pull", "--no-rebase", "--ff-only", "--no-autostash")
	}
	state, err := workspaceSyncInProgress(ctx, cwd)
	if err != nil {
		return nil, err
	}
	if state != "" {
		return pullConflict(ctx, cwd, state)
	}
	branch, err := branchRequired(ctx, cwd, "branch", "--show-current")
	if err != nil {
		return nil, err
	}
	if branch != "" {
		before, err := inspectBasePush(ctx, cwd, branch)
		if err != nil {
			return nil, err
		}
		if before.Upstream != nil {
			if _, err := fetchBranchUpstream(ctx, cwd, branch); err != nil {
				return nil, err
			}
			if count, ok := branchGit(ctx, cwd, "rev-list", "--count", "HEAD..@{upstream}"); ok && count == "0" {
				return map[string]any{"upToDate": map[string]string{"upstream": *before.Upstream}}, nil
			}
		}
	}
	flag := "--rebase"
	if strategy == "merge" {
		flag = "--no-rebase"
	}
	if err := syncGit(ctx, cwd, "pull", flag); err != nil {
		if state, _ := workspaceSyncInProgress(ctx, cwd); state != "" {
			return pullConflict(ctx, cwd, state)
		}
		return nil, err
	}
	return "clean", nil
}
