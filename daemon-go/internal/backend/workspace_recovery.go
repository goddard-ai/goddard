package backend

import (
	"context"
	"encoding/json"
	"errors"
	"maps"
	"os"
	"path/filepath"
	"reflect"
	"strconv"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
)

func (b *StableRuntimeBackend) RecoverTaskWorkspace(ctx context.Context, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "session_id", "path", "restore")
	if err != nil {
		return nil, err
	}
	task, err := checkpointSessionField(fields, "session_id")
	if err != nil {
		return nil, err
	}
	var path *string
	var restore *bool
	if v := fields["path"]; v != nil && json.Unmarshal(v, &path) != nil {
		return nil, errors.New("invalid checkout path")
	}
	if json.Unmarshal(fields["restore"], &restore) != nil || restore == nil {
		return nil, errors.New("invalid restore flag")
	}
	if *restore && path != nil {
		return nil, errors.New("choose either an existing checkout or snapshot restoration")
	}
	if b.Sessions == nil {
		return nil, errors.New("task workspace recovery requires the session daemon")
	}
	release, err := b.LockBossTaskLifecycles(ctx, task)
	if err != nil {
		return nil, err
	}
	defer release()
	b.lifecycle.RLock()
	defer b.lifecycle.RUnlock()
	b.mu.Lock()
	route := b.routes[task]
	b.mu.Unlock()
	var cwd string
	if route != nil {
		route.mu.Lock()
		defer route.mu.Unlock()
		b.mu.Lock()
		current := b.routes[task] == route
		b.mu.Unlock()
		if !current || route.cwd == "" {
			return nil, errors.New("cannot verify the current provider checkout")
		}
		cwd = route.cwd
	}
	expected, columns, err := b.Sessions.BeginSessionUpdate(ctx, task)
	if err != nil {
		return nil, err
	}
	projects, _ := b.Sessions.CatalogSnapshot()
	var project string
	for _, p := range projects {
		if p.ID == columns.ProjectID && p.FriendPeerID == nil {
			project = p.Path
			break
		}
	}
	if project == "" {
		return nil, errors.New("task project not found")
	}
	workspace := map[string]any{"kind": "local"}
	if v := expected["workspace"]; len(v) > 0 && json.Unmarshal(v, &workspace) != nil {
		return nil, errors.New("invalid saved workspace")
	}
	// A concrete list column can be newer than the archived detail.
	if columns.Workspace != nil {
		var saved map[string]any
		if json.Unmarshal([]byte(*columns.Workspace), &saved) != nil {
			return nil, errors.New("invalid workspace column")
		}
		if saved["kind"] == "worktree" {
			workspace = saved
		}
	}
	result := func(value any) (json.RawMessage, error) {
		return workspaceResult(map[string]any{"type": "taskWorkspace", "workspace": value})
	}
	save := func(value map[string]any) (json.RawMessage, error) {
		candidate := maps.Clone(expected)
		if value["kind"] == "local" {
			delete(candidate, "workspace")
			columns.Workspace = nil
		} else {
			encoded, err := json.Marshal(value)
			if err != nil {
				return nil, err
			}
			saved := string(encoded)
			columns.Workspace = &saved
			candidate["workspace"] = encoded
		}
		b.mu.Lock()
		same := b.routes[task] == route
		b.mu.Unlock()
		if !same {
			return nil, storage.ErrSessionWriteConflict
		}
		change := storage.LiveSessionChange{Expected: expected, Candidate: candidate, Columns: columns}
		if err := b.Sessions.ApplySessionChanges(ctx, []storage.LiveSessionChange{change}, nil); err != nil {
			return nil, err
		}
		return result(value)
	}
	if cwd == "" && workspace["kind"] != "newWorktree" || cwd != "" && (workspace["path"] == cwd || workspace["kind"] == "local" && cwd == project) {
		if columns.Workspace != nil && workspace["kind"] == "worktree" && !sameWorkspaceDetail(expected["workspace"], workspace) {
			return save(workspace)
		}
		return result(workspace)
	}
	borrowed := cwd != "" || path != nil
	target := cwd
	if cwd == "" {
		switch {
		case path != nil:
			if *path == "" {
				return nil, errors.New("the selected checkout is unavailable")
			}
			target, err = canonicalExisting(*path)
			if err != nil {
				return nil, errors.New("the selected checkout is unavailable")
			}
		case *restore:
			target, err = restoreTaskCheckout(ctx, project, task)
			if err != nil {
				return nil, err
			}
		default:
			return result(nil)
		}
	}
	common, err := gitCommonDir(ctx, project)
	if err != nil {
		return nil, err
	}
	if common == nil {
		return nil, errors.New("the task project is not a Git repository")
	}
	if _, statErr := os.Stat(target); cwd == "" || !os.IsNotExist(statErr) {
		actual, err := gitCommonDir(ctx, target)
		if err != nil {
			return nil, err
		}
		if actual == nil || *actual != *common {
			return nil, errors.New("choose a checkout belonging to this task's repository")
		}
	}
	if canonicalBranchPath(project) == target {
		return save(map[string]any{"kind": "local"})
	}
	recovered := map[string]any{"kind": "worktree", "path": target, "name": filepath.Base(target)}
	if workspace["kind"] == "newWorktree" && workspace["baseBranch"] != nil {
		recovered["baseBranch"] = workspace["baseBranch"]
	}
	if borrowed {
		recovered["borrowed"] = true
	}
	return save(recovered)
}

func sameWorkspaceDetail(raw json.RawMessage, workspace map[string]any) bool {
	var detail map[string]any
	return json.Unmarshal(raw, &detail) == nil && reflect.DeepEqual(detail, workspace)
}

func restoreTaskCheckout(ctx context.Context, project, task string) (string, error) {
	repo, relative, err := resolveWorktreeProject(ctx, project)
	if err != nil {
		return "", err
	}
	commit, err := resolveHistoryCommit(ctx, repo, "refs/waku/session-"+task+"-archive")
	if err != nil {
		return "", err
	}
	var recorded string
	if commit == nil {
		turns, err := workspaceSessionTurnRefs(ctx, repo, task)
		if err != nil {
			return "", err
		}
		if len(turns) == 0 {
			return "", errors.New("no saved checkpoint is available; choose the existing worktree instead")
		}
		count := strconv.FormatUint(turns[len(turns)-1], 10)
		prefix := workspaceTurnRefPrefix(task)
		commit, err = resolveHistoryCommit(ctx, repo, prefix+count)
		if err != nil {
			return "", err
		}
		if commit == nil {
			return "", errors.New("saved checkpoint is unavailable")
		}
		recorded = prefix + "base-" + count
	}
	parent, err := resolveHistoryCommit(ctx, repo, *commit+"^1")
	if err != nil {
		return "", err
	}
	if parent == nil && recorded != "" {
		parent, err = resolveHistoryCommit(ctx, repo, recorded)
		if err != nil {
			return "", err
		}
	}
	if parent == nil {
		return "", errors.New("the saved snapshot has no recorded commit history; choose an existing worktree instead")
	}
	created, err := addNamedWorktree(ctx, repo, relative, nil, *parent, *commit)
	if err != nil {
		return "", err
	}
	return created.Path, nil
}
