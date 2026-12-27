package backend

import (
	"context"
	"crypto/rand"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"time"
	"unicode"
)

type createdWorktree struct {
	Path       string `json:"path"`
	Name       string `json:"name"`
	LFSSkipped bool   `json:"lfs_skipped"`
}

func canonicalExisting(path string) (string, error) {
	absolute, err := filepath.Abs(path)
	if err != nil {
		return "", err
	}
	return filepath.EvalSymlinks(absolute)
}
func resolveWorktreeProject(ctx context.Context, path string) (string, string, error) {
	project, err := canonicalExisting(path)
	if err != nil {
		return "", "", err
	}
	read, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	root, err := branchRequired(read, project, "rev-parse", "--show-toplevel")
	if err != nil {
		return "", "", err
	}
	repository, err := canonicalExisting(root)
	if err != nil {
		return "", "", err
	}
	relative, err := filepath.Rel(repository, project)
	if err != nil || relative == ".." || strings.HasPrefix(relative, ".."+string(filepath.Separator)) {
		return "", "", errors.New("the project is outside its Git repository root")
	}
	return repository, relative, nil
}
func worktreeName(value *string) (string, bool) {
	if value == nil {
		return "", false
	}
	name := strings.TrimSpace(*value)
	if name == "" || name == "." || name == ".." || strings.ContainsAny(name, "/\\") || strings.IndexFunc(name, unicode.IsControl) >= 0 {
		return "", false
	}
	return name, true
}
func randomWorktreeName() (string, error) {
	var entropy [2]byte
	if _, err := rand.Read(entropy[:]); err != nil {
		return "", err
	}
	return worktreeAdjectives[int(entropy[0])%len(worktreeAdjectives)] + "-" + worktreeNouns[int(entropy[1])%len(worktreeNouns)], nil
}
func worktreeMutation(ctx context.Context, cwd string, args ...string) (workspaceGitResult, error) {
	timeout, cancel := context.WithTimeout(ctx, 120*time.Second)
	defer cancel()
	return mutateWorkspaceGit(timeout, cwd, args...)
}
func worktreeWithLFS(ctx context.Context, repository string, args ...string) (bool, error) {
	result, err := worktreeMutation(ctx, repository, args...)
	if err != nil {
		return false, err
	}
	if result.exitCode == 0 {
		return false, nil
	}
	stderr := string(result.stderr)
	if !strings.Contains(stderr, "smudge filter lfs failed") && !strings.Contains(stderr, "subprocess 'git-lfs") && !strings.Contains(stderr, "filter 'git-lfs") {
		return false, branchGitFailure(result)
	}
	retry := append([]string{"-c", "filter.lfs.smudge=", "-c", "filter.lfs.process=", "-c", "filter.lfs.required=false"}, args...)
	result, err = worktreeMutation(ctx, repository, retry...)
	if err != nil {
		return false, err
	}
	if result.exitCode != 0 {
		return false, branchGitFailure(result)
	}
	return true, nil
}
func syncWorktreeBase(ctx context.Context, repository, base string, syncDefault bool, whitelist []string) {
	eligible := false
	for _, entry := range whitelist {
		if entry == base {
			eligible = true
			break
		}
	}
	read, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	if syncDefault {
		if remote, ok := branchGit(read, repository, "symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"); ok {
			local, ok := strings.CutPrefix(remote, "origin/")
			eligible = eligible || (ok && local == base)
		}
	}
	if !eligible {
		return
	}
	upstream, ok := branchGit(read, repository, "rev-parse", "--abbrev-ref", "--symbolic-full-name", base+"@{upstream}")
	if !ok {
		return
	}
	remote, branch, ok := strings.Cut(upstream, "/")
	if !ok {
		return
	}
	_, _ = worktreeMutation(ctx, repository, "fetch", remote, branch+":"+base)
}
func registeredWorktrees(ctx context.Context, repository string) (map[string]bool, error) {
	read, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	output, err := branchRequired(read, repository, "worktree", "list", "--porcelain")
	if err != nil {
		return nil, err
	}
	result := map[string]bool{}
	for _, line := range strings.Split(output, "\n") {
		if path, ok := strings.CutPrefix(line, "worktree "); ok {
			result[canonicalBranchPath(strings.TrimSpace(path))] = true
		}
	}
	return result, nil
}
func createWorkspaceWorktree(ctx context.Context, project string, name, base *string, syncDefault bool, syncBranches []string) (*createdWorktree, error) {
	repository, relative, err := resolveWorktreeProject(ctx, project)
	if err != nil {
		return nil, err
	}
	selected := ""
	if base != nil {
		selected = strings.TrimSpace(*base)
	}
	if selected == "" {
		read, cancel := context.WithTimeout(ctx, 30*time.Second)
		var ok bool
		selected, ok = defaultProjectRef(read, repository)
		cancel()
		if !ok {
			return nil, errors.New("could not resolve default base ref")
		}
	}
	if syncDefault || len(syncBranches) > 0 {
		syncWorktreeBase(ctx, repository, selected, syncDefault, syncBranches)
	}
	read, cancel := context.WithTimeout(ctx, 30*time.Second)
	_, err = branchRequired(read, repository, "rev-parse", "--verify", selected+"^{commit}")
	cancel()
	if err != nil {
		return nil, fmt.Errorf("base ref `%s` is unavailable: %w", selected, err)
	}
	return addNamedWorktree(ctx, repository, relative, name, selected, "")
}
func addNamedWorktree(ctx context.Context, repository, relative string, name *string, selected, carry string) (*createdWorktree, error) {
	var err error
	repoName := filepath.Base(repository)
	parent := filepath.Dir(repository)
	if repoName == "." || repoName == string(filepath.Separator) || parent == repository {
		return nil, errors.New("could not name worktree")
	}
	root := filepath.Join(parent, "worktrees", repoName)
	if err = os.MkdirAll(root, 0755); err != nil {
		return nil, err
	}
	registered, err := registeredWorktrees(ctx, repository)
	if err != nil {
		return nil, err
	}
	chosen, explicit := worktreeName(name)
	for attempt := 0; attempt < 101; attempt++ {
		if !explicit {
			chosen, err = randomWorktreeName()
			if err != nil {
				return nil, err
			}
			if attempt == 100 {
				id, e := runtimeUUID()
				if e != nil {
					return nil, e
				}
				chosen += "-" + strings.ReplaceAll(id, "-", "")[:8]
			}
		}
		claim := filepath.Join(root, chosen)
		target := filepath.Join(claim, repoName)
		if registered[canonicalBranchPath(claim)] || registered[canonicalBranchPath(target)] {
			if explicit {
				return nil, fmt.Errorf("a worktree named `%s` already exists", chosen)
			}
			continue
		}
		if err = os.Mkdir(claim, 0755); err != nil {
			if os.IsExist(err) {
				if explicit {
					return nil, fmt.Errorf("a worktree named `%s` already exists", chosen)
				}
				continue
			}
			return nil, err
		}
		skipped, err := worktreeWithLFS(ctx, repository, "worktree", "add", "--detach", "--", target, selected)
		if err != nil {
			// Only remove empty directories created by this attempt. A failed filter
			// may have produced user-visible files that must not be discarded.
			_ = os.Remove(target)
			_ = os.Remove(claim)
			return nil, err
		}
		if carry != "" {
			fallback, err := carryWorktreeState(ctx, target, carry)
			if err != nil {
				return nil, err
			}
			skipped = skipped || fallback
		}
		projectPath := filepath.Join(target, relative)
		info, err := os.Stat(projectPath)
		if err != nil || !info.IsDir() {
			return nil, fmt.Errorf("Git created the worktree, but its project directory is missing: %s", projectPath)
		}
		return &createdWorktree{Path: projectPath, Name: chosen, LFSSkipped: skipped}, nil
	}
	return nil, errors.New("could not allocate a unique Git worktree name")
}

func savedRegisteredWorkspace(ctx context.Context, raw json.RawMessage, projectPath, admittedPath string) (string, error) {
	if !filepath.IsAbs(projectPath) || !filepath.IsAbs(admittedPath) {
		return "", errors.New("dispatch requires a registered local project")
	}
	project, err := canonicalExisting(projectPath)
	if err != nil {
		return "", err
	}
	admitted, err := canonicalExisting(admittedPath)
	if err != nil {
		return "", err
	}
	if admitted != project {
		return "", errors.New("task project differs from the admitted checkout")
	}
	if len(raw) == 0 || string(raw) == "null" {
		return project, validRepoCWD(project)
	}
	var workspace struct {
		Kind, Path string
		AdoptedBy  *string
	}
	if err = json.Unmarshal(raw, &workspace); err != nil {
		return "", err
	}
	if workspace.Kind == "local" {
		return project, validRepoCWD(project)
	}
	if workspace.Kind != "worktree" || workspace.AdoptedBy != nil || !filepath.IsAbs(workspace.Path) {
		return "", errors.New("task has no usable prepared worktree")
	}
	cwd, err := canonicalExisting(workspace.Path)
	if err != nil {
		return "", err
	}
	_, relative, err := resolveWorktreeProject(ctx, project)
	if err != nil {
		return "", err
	}
	entries, err := listRepoWorktrees(ctx, project, true)
	if err != nil {
		return "", err
	}
	if entries != nil {
		for _, entry := range *entries {
			if !entry.IsMain && canonicalBranchPath(filepath.Join(entry.Path, relative)) == cwd {
				return cwd, validRepoCWD(cwd)
			}
		}
	}
	return "", errors.New("task worktree is not registered in the admitted project")
}
