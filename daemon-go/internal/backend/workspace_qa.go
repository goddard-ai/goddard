package backend

import (
	"context"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type qaCheckout struct {
	Session        *string              `json:"sessionId"`
	OriginalHead   *string              `json:"originalHead"`
	OriginalBranch *string              `json:"originalBranch"`
	BaseBranch     string               `json:"baseBranch"`
	BaseSHA        string               `json:"baseSha"`
	Branch         string               `json:"qaBranch"`
	Commit         workspaceCommitEntry `json:"commit"`
	Worktree       createdWorktree      `json:"worktree"`
}

func (b *WorkspaceFileBackend) workspaceQA(ctx context.Context, action string, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "cwd", "preferred_branch", "branch", "primary_checkout", "checkout")
	if err != nil {
		return nil, err
	}
	var cwd, branch string
	if err := requiredWorkspaceString(fields, "cwd", &cwd); err != nil {
		return nil, err
	}
	release, err := b.lockWorkspaceIntegration(ctx, cwd)
	if err != nil {
		return nil, err
	}
	defer release()
	switch action {
	case "qaDefaults":
		if err := requiredWorkspaceString(fields, "preferred_branch", &branch); err != nil {
			return nil, err
		}
		return qaDefaults(ctx, cwd, branch)
	case "qaStart":
		if err := requiredWorkspaceString(fields, "branch", &branch); err != nil {
			return nil, err
		}
		var primary bool
		if raw := fields["primary_checkout"]; raw != nil && (string(raw) == "null" || json.Unmarshal(raw, &primary) != nil) {
			return nil, errors.New("invalid primary checkout flag")
		}
		checkout, err := startQA(ctx, cwd, branch, primary)
		if err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": "qaStarted", "checkout": checkout})
	}
	checkout, err := decodeQA(fields["checkout"])
	if err != nil {
		return nil, err
	}
	switch action {
	case "qaFinish":
		err = checkout.finish(ctx, cwd)
	case "qaCheck":
		err = checkout.unchanged(ctx, cwd)
	case "qaPromote":
		err = checkout.promote(ctx, cwd)
	default:
		return nil, errors.New("invalid QA operation")
	}
	if err != nil {
		return nil, err
	}
	return workspaceResult(map[string]any{"type": "ack"})
}

func decodeQA(raw []byte) (*qaCheckout, error) {
	var q qaCheckout
	if json.Unmarshal(raw, &q) != nil || q.Worktree.Path == "" || q.BaseBranch == "" || q.Branch == "" || q.BaseSHA == "" || q.Commit.SHA == "" {
		return nil, errors.New("invalid QA checkout")
	}
	if q.Session != nil {
		id, err := wireuuid.Normalize(*q.Session)
		if err != nil {
			return nil, err
		}
		q.Session = &id
	}
	return &q, nil
}

func qaRemoteDefault(ctx context.Context, cwd string) (string, error) {
	result, err := worktreeMutation(ctx, cwd, "ls-remote", "--symref", "origin", "HEAD")
	if err != nil {
		return "", err
	}
	if result.exitCode != 0 {
		return "", branchGitFailure(result)
	}
	for line := range strings.SplitSeq(string(result.stdout), "\n") {
		if ref, ok := strings.CutPrefix(line, "ref: refs/heads/"); ok {
			if name, ok := strings.CutSuffix(ref, "\tHEAD"); ok {
				return checkedQABranch(ctx, cwd, name)
			}
		}
	}
	return "", errors.New("origin does not advertise a default branch")
}

func qaDefaults(ctx context.Context, cwd, preferred string) (json.RawMessage, error) {
	base, err := qaRemoteDefault(ctx, cwd)
	if err != nil {
		return nil, err
	}
	branch := "dev"
	if base == "dev" {
		branch = "qa"
	}
	for _, candidate := range []string{strings.TrimSpace(preferred), "qa", "dev"} {
		if candidate != "" && candidate != base {
			if _, ok := branchGit(ctx, cwd, "show-ref", "--verify", "--quiet", "refs/heads/"+candidate); ok {
				branch = candidate
				break
			}
		}
	}
	file := func(name string) bool {
		info, err := os.Stat(filepath.Join(cwd, name))
		return err == nil && info.Mode().IsRegular()
	}
	manager := "npm"
	switch {
	case file("bun.lock") || file("bun.lockb"):
		manager = "bun"
	case file("pnpm-lock.yaml"):
		manager = "pnpm"
	case file("yarn.lock"):
		manager = "yarn"
	}
	var dev, install string
	if data, ok := readCommandText(filepath.Join(cwd, "package.json"), 16<<20); ok && json.Valid([]byte(data)) {
		var manifest struct {
			Scripts map[string]any `json:"scripts"`
		}
		if json.Unmarshal([]byte(data), &manifest) == nil {
			for _, script := range []string{"dev", "start"} {
				if _, ok := manifest.Scripts[script].(string); ok {
					dev = manager + " run " + script
					break
				}
			}
		}
		install = manager + " install"
		if manager == "npm" && file("package-lock.json") {
			install = "npm ci"
		}
		if manager == "bun" || manager == "pnpm" {
			install += " --frozen-lockfile"
		}
	}
	return workspaceResult(map[string]any{"type": "qaDefaults", "config": map[string]any{"branch": branch, "devCommand": dev, "installCommand": install, "primaryCheckout": false, "dependenciesReady": false, "serverUrl": "", "provider": nil, "model": nil}})
}

func qaFetchBase(ctx context.Context, cwd string) (string, string, error) {
	branch, err := qaRemoteDefault(ctx, cwd)
	if err != nil {
		return "", "", err
	}
	remote := "refs/remotes/origin/" + branch
	if err := syncGit(ctx, cwd, "fetch", "origin", "+refs/heads/"+branch+":"+remote); err != nil {
		return "", "", err
	}
	sha, err := branchRequired(ctx, cwd, "rev-parse", "--verify", remote)
	return branch, sha, err
}

func qaSoleParent(ctx context.Context, cwd, sha, expected string) error {
	if _, err := hex.DecodeString(sha); err != nil || len(sha) != 40 && len(sha) != 64 {
		return errors.New("invalid QA commit identity")
	}
	parents, err := branchRequired(ctx, cwd, "show", "-s", "--format=%P", sha)
	if err != nil {
		return err
	}
	if parents != expected {
		return errors.New("the QA commit must have exactly one parent: the reviewed default-branch tip")
	}
	return nil
}

func startQA(ctx context.Context, cwd, branch string, primary bool) (*qaCheckout, error) {
	if primary {
		entries, err := listRepoWorktrees(ctx, cwd, true)
		if err != nil {
			return nil, err
		}
		if entries == nil || len(*entries) == 0 || !(*entries)[0].IsMain {
			return nil, errors.New("primary checkout unavailable")
		}
		cwd = (*entries)[0].Path
	}
	branch = strings.TrimSpace(branch)
	if branch == "" {
		return nil, errors.New("choose a QA branch")
	}
	branch, err := checkedQABranch(ctx, cwd, branch)
	if err != nil {
		return nil, err
	}
	base, sha, err := qaFetchBase(ctx, cwd)
	if err != nil {
		return nil, err
	}
	if branch == base {
		return nil, errors.New("the QA branch cannot be the default branch")
	}
	source := "refs/heads/" + branch
	if _, ok := branchGit(ctx, cwd, "show-ref", "--verify", "--quiet", source); !ok {
		return nil, fmt.Errorf("local QA branch %s does not exist", branch)
	}
	if _, ok := branchGit(ctx, cwd, "merge-base", "--is-ancestor", sha, source); !ok {
		return nil, fmt.Errorf("%s has diverged from origin/%s; reconcile the branches before starting QA", branch, base)
	}
	commits, err := branchRequired(ctx, cwd, "rev-list", "--first-parent", "--reverse", sha+".."+source)
	if err != nil {
		return nil, err
	}
	next, _, _ := strings.Cut(commits, "\n")
	if next == "" {
		return nil, errors.New("there are no commits waiting for QA")
	}
	if err := qaSoleParent(ctx, cwd, next, sha); err != nil {
		return nil, err
	}
	commit, err := historyCommitEntry(ctx, cwd, next)
	if err != nil {
		return nil, err
	}
	id, err := wireuuid.New()
	if err != nil {
		return nil, err
	}
	q := &qaCheckout{Session: &id, BaseBranch: base, BaseSHA: sha, Branch: branch, Commit: commit}
	if primary {
		return q.borrow(ctx, cwd)
	}
	worktree, err := createWorkspaceWorktree(ctx, cwd, nil, &next, false, nil)
	if err != nil {
		return nil, err
	}
	q.Worktree = *worktree
	return q, nil
}

func (q *qaCheckout) promote(ctx context.Context, cwd string) error {
	if err := q.unchanged(ctx, cwd); err != nil {
		return err
	}
	branch, base, err := qaFetchBase(ctx, cwd)
	if err != nil {
		return err
	}
	if branch != q.BaseBranch {
		return errors.New("the remote default branch changed; start a fresh QA session")
	}
	if base == q.Commit.SHA {
		return nil
	}
	if base != q.BaseSHA {
		return fmt.Errorf("origin/%s moved since this QA session started; start a fresh QA session", branch)
	}
	source, err := checkedQABranch(ctx, cwd, q.Branch)
	if err != nil {
		return err
	}
	if source == branch {
		return errors.New("the QA branch cannot be the default branch")
	}
	fetchReviewNotes(ctx, cwd)
	if err := recordReview(ctx, cwd, "refs/heads/"+source, q.Commit.SHA, "approved"); err != nil {
		return err
	}
	if err := q.unchanged(ctx, cwd); err != nil {
		return err
	}
	// Refuse a concurrent move in either direction, including a rewind.
	target := "refs/heads/" + branch
	return syncGit(ctx, cwd, "push", "--force-with-lease="+target+":"+base, "origin", q.Commit.SHA+":"+target)
}
