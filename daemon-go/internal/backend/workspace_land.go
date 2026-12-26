package backend

import (
	"context"
	"encoding/json"
	"errors"
	"strconv"
	"sync"
	"time"
)

type repositoryIntegrationGate struct {
	mu      sync.Mutex
	entries map[string]*repositoryIntegration
}

type repositoryIntegration struct {
	slot chan struct{}
	refs int
}

func (g *repositoryIntegrationGate) acquire(ctx context.Context, repository string) (func(), error) {
	g.mu.Lock()
	if g.entries == nil {
		g.entries = make(map[string]*repositoryIntegration)
	}
	entry := g.entries[repository]
	if entry == nil {
		entry = &repositoryIntegration{slot: make(chan struct{}, 1)}
		g.entries[repository] = entry
	}
	entry.refs++
	g.mu.Unlock()
	drop := func() {
		g.mu.Lock()
		defer g.mu.Unlock()
		entry.refs--
		if entry.refs == 0 {
			delete(g.entries, repository)
		}
	}
	select {
	case entry.slot <- struct{}{}:
		return func() {
			<-entry.slot
			drop()
		}, nil
	case <-ctx.Done():
		drop()
		return nil, ctx.Err()
	}
}

func (b *WorkspaceFileBackend) workspaceLandOperation(ctx context.Context, task string, raw json.RawMessage, queued *landingEntry) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "cwd", "base", "strategy")
	if err != nil {
		return nil, err
	}
	var cwd, strategy string
	if err := requiredWorkspaceString(fields, "cwd", &cwd); err != nil {
		return nil, err
	}
	if err := requiredWorkspaceString(fields, "strategy", &strategy); err != nil || (strategy != "rebase" && strategy != "merge") {
		return nil, errors.New("invalid integration strategy")
	}
	var recorded *string
	if value, exists := fields["base"]; exists && json.Unmarshal(value, &recorded) != nil {
		return nil, errors.New("invalid landing base")
	}
	ctx, cancel := context.WithTimeout(ctx, 2*time.Minute)
	defer cancel()
	release, err := b.lockWorkspaceIntegration(ctx, cwd)
	if err != nil {
		return nil, err
	}
	defer release()
	if queued != nil {
		repo, err := gitCommonDir(ctx, cwd)
		if err != nil {
			return nil, err
		}
		if repo == nil || *repo != queued.request.repository {
			return nil, errors.New("landing permit belongs to another repository")
		}
		source, err := readWorkspaceLandingSource(ctx, cwd)
		if err != nil {
			return nil, err
		}
		if source != queued.source {
			return nil, errors.New("worktree changed while queued; run /land again")
		}
	}

	current, err := gitPanelOptional(ctx, cwd, "symbolic-ref", "--quiet", "HEAD")
	if err != nil {
		return nil, err
	}
	base, err := checkoutLandBase(ctx, cwd, current, recorded)
	if err != nil {
		return nil, err
	}
	if base == "" {
		return nil, errors.New("could not find a base branch to land on")
	}
	if queued != nil {
		q := b.landingQueue
		q.mu.Lock()
		queued.job.Base = &base
		q.changed(queued.job.QueueID)
		q.mu.Unlock()
	}

	progress, err := workspaceSyncInProgress(ctx, cwd)
	if err != nil {
		return nil, err
	}
	if progress != "" {
		return b.workspaceLandConflict(ctx, task, cwd, base, progress)
	}
	ref := "refs/heads/" + base
	baseCommit, err := branchRequired(ctx, cwd, "rev-parse", "--verify", ref)
	if err != nil {
		return nil, err
	}
	already, err := workspaceContainsCommit(ctx, cwd, "HEAD", baseCommit)
	if err != nil {
		return nil, err
	}
	if already {
		b.recordWorkspaceLand(ctx, task, cwd, "alreadyLanded")
		return workspaceResult(map[string]any{"type": "land", "outcome": map[string]any{
			"alreadyLanded": map[string]string{"base": base},
		}})
	}
	containsBase, err := workspaceContainsCommit(ctx, cwd, baseCommit, "HEAD")
	if err != nil {
		return nil, err
	}
	if !containsBase {
		progress, err := integrateWorkspace(ctx, cwd, baseCommit, nil, strategy, true)
		if err != nil {
			return nil, err
		}
		if progress != "" {
			return b.workspaceLandConflict(ctx, task, cwd, base, progress)
		}
	}
	head, err := branchRequired(ctx, cwd, "rev-parse", "HEAD")
	if err != nil {
		return nil, err
	}
	rangeRef := baseCommit + ".." + head
	commits, err := historyMetadata(ctx, cwd, []string{rangeRef}, 0, 50)
	if err != nil {
		return nil, err
	}
	if err := attachHistoryStats(ctx, cwd, commits); err != nil {
		return nil, err
	}
	count, err := branchRequired(ctx, cwd, "rev-list", "--count", rangeRef)
	if err != nil {
		return nil, err
	}
	total, err := strconv.ParseUint(count, 10, 64)
	if err != nil {
		return nil, err
	}
	if err := fastForwardWorkspaceBase(ctx, cwd, base, ref, baseCommit, head); err != nil {
		return nil, err
	}
	b.recordWorkspaceLand(ctx, task, cwd, "landed")
	return workspaceResult(map[string]any{"type": "land", "outcome": map[string]any{
		"landed": map[string]any{"base": base, "commits": commits, "ahead": total},
	}})
}

func (b *WorkspaceFileBackend) workspaceLandConflict(ctx context.Context, task, cwd, base, progress string) (json.RawMessage, error) {
	payload, err := workspaceIntegrationConflict(ctx, cwd, "land", base, progress)
	if err == nil && progress == "rebase" {
		b.recordWorkspaceLand(ctx, task, cwd, "rebaseConflict")
	}
	return payload, err
}

func (b *WorkspaceFileBackend) recordWorkspaceLand(ctx context.Context, task, cwd, outcome string) {
	if b.Sessions == nil {
		return
	}
	ctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), 5*time.Second)
	defer cancel()
	changed, err := b.Sessions.RecordWorkspaceLanding(ctx, task, cwd, outcome, time.Now())
	if b.OnLandingActivity != nil && (changed || err != nil) {
		b.OnLandingActivity(err)
	}
}

func (b *WorkspaceFileBackend) lockWorkspaceIntegration(ctx context.Context, cwd string) (func(), error) {
	repository, err := gitCommonDir(ctx, cwd)
	if err != nil {
		return nil, err
	}
	if repository == nil {
		return nil, errors.New("workspace is not a Git repository")
	}
	return b.integrations.acquire(ctx, *repository)
}

func fastForwardWorkspaceBase(ctx context.Context, cwd, base, ref, expected, head string) error {
	worktrees, err := listRepoWorktrees(ctx, cwd, true)
	if err != nil {
		return err
	}
	if worktrees == nil {
		return errors.New("could not read the repository worktrees")
	}
	var checkout string
	for _, candidate := range *worktrees {
		if candidate.Branch == nil || *candidate.Branch != base {
			continue
		}
		if checkout != "" {
			return errors.New("the base branch is checked out in multiple worktrees")
		}
		checkout = candidate.Path
	}
	args := []string{"update-ref", ref, head, expected}
	if checkout != "" {
		current, err := branchRequired(ctx, checkout, "symbolic-ref", "HEAD")
		if err != nil {
			return err
		}
		tip, err := branchRequired(ctx, checkout, "rev-parse", "HEAD")
		if err != nil {
			return err
		}
		if current != ref || tip != expected {
			return errors.New("base checkout changed during landing")
		}
		cwd, args = checkout, []string{"merge", "--no-autostash", "--ff-only", head}
	}
	result, err := mutateWorkspaceGit(ctx, cwd, args...)
	if err != nil {
		return err
	}
	if result.exitCode != 0 {
		return branchGitFailure(result)
	}
	return nil
}
