package backend

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
)

func (b *WorkspaceFileBackend) worktreeLifecycle(ctx context.Context, action string, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "project_path", "path", "base_ref", "branch", "force", "name")
	if err != nil {
		return nil, err
	}
	var project, path string
	if action != "createWorktreeFromCheckout" {
		if err := requiredWorkspaceString(fields, "path", &path); err != nil {
			return nil, err
		}
		if !filepath.IsAbs(path) {
			return nil, errors.New("expected an absolute worktree path")
		}
	}
	cwd := path
	if action == "createWorktreeFromCheckout" || action == "ensureWorktree" {
		if err := requiredWorkspaceString(fields, "project_path", &project); err != nil {
			return nil, err
		}
		cwd = project
	}
	if action == "ensureWorktree" {
		if _, err := os.Lstat(path); !os.IsNotExist(err) {
			return ensuredWorktree(false, nil)
		}
	}
	unlock, err := b.lockWorkspaceIntegration(ctx, cwd)
	if err != nil {
		return nil, err
	}
	defer unlock()
	switch action {
	case "createWorktreeFromCheckout":
		var name *string
		if v := fields["name"]; v != nil && json.Unmarshal(v, &name) != nil {
			return nil, errors.New("invalid worktree name")
		}
		created, err := createFromCheckout(ctx, project, name)
		if err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": "worktreeCreated", "worktree": created})
	case "ensureWorktree":
		var branch, ref string
		for key, target := range map[string]*string{"branch": &branch, "base_ref": &ref} {
			if v := fields[key]; v != nil && json.Unmarshal(v, target) != nil {
				return nil, fmt.Errorf("invalid %s", key)
			}
		}
		return ensureWorktree(ctx, project, path, strings.TrimSpace(branch), strings.TrimSpace(ref))
	case "resetWorktree":
		var base string
		if err := requiredWorkspaceString(fields, "base_ref", &base); err != nil {
			return nil, err
		}
		return resetWorktree(ctx, path, base)
	case "removeWorktree":
		var force bool
		if v := fields["force"]; v != nil && (string(v) == "null" || json.Unmarshal(v, &force) != nil) {
			return nil, errors.New("invalid force")
		}
		if err := removeWorktree(ctx, path, force); err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": "ack"})
	}
	return nil, errors.New("invalid worktree operation")
}

func createFromCheckout(ctx context.Context, project string, name *string) (*createdWorktree, error) {
	repo, relative, err := resolveWorktreeProject(ctx, project)
	if err != nil {
		return nil, err
	}
	head, err := resolveHistoryCommit(ctx, repo, "HEAD")
	if err != nil {
		return nil, err
	}
	tree, err := workspaceWorkingTree(ctx, repo, head)
	if err != nil {
		return nil, err
	}
	var parents []string
	if head != nil {
		original, err := branchRequired(ctx, repo, "rev-parse", *head+"^{tree}")
		if err != nil {
			return nil, err
		}
		if original == tree {
			return addNamedWorktree(ctx, repo, relative, name, *head, "")
		}
		parents = []string{*head}
	}
	snapshot, err := workspaceCheckpointCommit(ctx, repo, tree, "Goddard worktree snapshot", parents)
	if err != nil {
		return nil, err
	}
	if head == nil {
		return addNamedWorktree(ctx, repo, relative, name, snapshot, "")
	}
	return addNamedWorktree(ctx, repo, relative, name, *head, snapshot)
}

func carryWorktreeState(ctx context.Context, path, snapshot string) (bool, error) {
	skipped, err := worktreeWithLFS(ctx, path, "read-tree", "-m", "-u", "HEAD", snapshot)
	if err != nil {
		return false, fmt.Errorf("could not carry the checkout's changes into the worktree: %w", err)
	}
	return skipped, syncGit(ctx, path, "reset", "--quiet")
}

func ensuredWorktree(created bool, branch *string) (json.RawMessage, error) {
	return workspaceResult(map[string]any{"type": "worktreeEnsured", "created": created, "branch": branch})
}

func ensureWorktree(ctx context.Context, project, path, branch, ref string) (json.RawMessage, error) {
	if _, err := os.Lstat(path); !os.IsNotExist(err) {
		return ensuredWorktree(false, nil)
	}
	repo, relative, err := resolveWorktreeProject(ctx, project)
	if err != nil {
		return nil, err
	}
	target := filepath.Clean(path)
	if relative != "." {
		var ok bool
		target, ok = strings.CutSuffix(target, string(filepath.Separator)+relative)
		if !ok || target == "" {
			return nil, fmt.Errorf("%s is not inside a worktree of %s", path, repo)
		}
	}
	if _, err := os.Lstat(target); !os.IsNotExist(err) {
		return nil, fmt.Errorf("refusing to recreate over existing worktree %s", target)
	}
	var base, carry string
	if ref != "" {
		commit, err := resolveHistoryCommit(ctx, repo, ref)
		if err != nil {
			return nil, err
		}
		if commit != nil {
			base = *commit
			parents, err := branchRequired(ctx, repo, "rev-list", "--parents", "-n", "1", base)
			if err != nil {
				return nil, err
			}
			if ids := strings.Fields(parents); len(ids) > 1 {
				carry = base
				base = ids[1]
			}
		}
	}
	var attached *string
	args := []string{"worktree", "add"}
	if branch != "" && !strings.HasPrefix(branch, "-") {
		if _, ok := branchGit(ctx, repo, "show-ref", "--verify", "--quiet", "refs/heads/"+branch); ok {
			attached = &branch
			base = branch
		}
	}
	if attached == nil {
		args = append(args, "--detach")
		if base == "" {
			var ok bool
			base, ok = defaultProjectRef(ctx, repo)
			if !ok {
				return nil, errors.New("could not resolve default base ref")
			}
		}
	}
	if err := syncGit(ctx, repo, "worktree", "prune"); err != nil {
		return nil, err
	}
	if _, err := worktreeWithLFS(ctx, repo, append(args, "--", target, base)...); err != nil {
		return nil, fmt.Errorf("could not recreate worktree %s: %w", target, err)
	}
	if carry != "" {
		if _, err := carryWorktreeState(ctx, target, carry); err != nil {
			return nil, err
		}
	}
	if info, err := os.Stat(path); err != nil || !info.IsDir() {
		return nil, fmt.Errorf("Git recreated the worktree, but its project directory is missing: %s", path)
	}
	return ensuredWorktree(true, attached)
}

func resetWorktree(ctx context.Context, path, base string) (json.RawMessage, error) {
	common, err := gitCommonDir(ctx, path)
	if err != nil {
		return nil, err
	}
	dir, err := branchRequired(ctx, path, "rev-parse", "--absolute-git-dir")
	if err != nil {
		return nil, err
	}
	if common == nil || canonicalBranchPath(dir) == canonicalBranchPath(*common) {
		return nil, fmt.Errorf("%s is not a linked worktree", path)
	}
	commit, err := resolveHistoryCommit(ctx, path, base)
	if err != nil {
		return nil, err
	}
	if commit == nil {
		return nil, errors.New("unavailable worktree base")
	}
	if err := syncGit(ctx, path, "switch", "--detach", "HEAD"); err != nil {
		return nil, err
	}
	if err := syncGit(ctx, path, "reset", "--quiet", "--hard", *commit); err != nil {
		return nil, err
	}
	snapshot, err := inspectBranches(ctx, path)
	if err != nil {
		return nil, err
	}
	if snapshot == nil {
		return nil, errors.New("the workspace is no longer a Git repository")
	}
	return workspaceResult(map[string]any{"type": "branchChanged", "snapshot": snapshot})
}

func removeWorktree(ctx context.Context, path string, force bool) error {
	root, _, err := resolveWorktreeProject(ctx, path)
	if err != nil {
		return err
	}
	common, err := gitCommonDir(ctx, root)
	if err != nil {
		return err
	}
	if common == nil {
		return errors.New("the worktree is not a Git repository")
	}
	repo := filepath.Dir(*common)
	args := []string{"worktree", "remove"}
	if force {
		args = append(args, "--force")
	}
	if err := syncGit(ctx, repo, append(args, "--", root)...); err != nil {
		return fmt.Errorf("could not remove worktree %s: %w", root, err)
	}
	parent := filepath.Dir(root)
	namespace := filepath.Join(filepath.Dir(repo), "worktrees", filepath.Base(repo))
	if filepath.Dir(parent) == namespace && filepath.Base(root) == filepath.Base(repo) {
		_ = os.Remove(parent)
	}
	return nil
}
