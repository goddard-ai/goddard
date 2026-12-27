package backend

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/friends"
)

type FriendGit struct{ Dir string }

func syncGit(ctx context.Context, dir string, args ...string) error {
	result, err := worktreeMutation(ctx, dir, args...)
	if err != nil {
		return err
	}
	if result.exitCode != 0 {
		return branchGitFailure(result)
	}
	return nil
}

func verifySyncRepo(ctx context.Context, c friends.Checkout) error {
	if !filepath.IsAbs(c.Repo) || c.Origin == "" {
		return errors.New("missing sync repository")
	}
	root, err := branchRequired(ctx, c.Repo, "rev-parse", "--show-toplevel")
	if err != nil {
		return err
	}
	origin, err := branchRequired(ctx, c.Repo, "remote", "get-url", "origin")
	if err != nil {
		return err
	}
	if canonicalBranchPath(root) != canonicalBranchPath(c.Repo) || friends.NormalizeOrigin(origin) != friends.NormalizeOrigin(c.Origin) {
		return errors.New("sync checkout or origin changed")
	}
	return nil
}

func (g FriendGit) Fetch(ctx context.Context, c friends.Checkout) error {
	if err := verifySyncRepo(ctx, c); err != nil {
		return err
	}
	return syncGit(ctx, c.Repo, "fetch", "origin")
}

func syncTips(ctx context.Context, c friends.Checkout) (string, string, error) {
	if err := verifySyncRepo(ctx, c); err != nil {
		return "", "", err
	}
	if c.Branch == "" || strings.HasPrefix(c.Branch, "-") || c.Branch == "HEAD" {
		return "", "", errors.New("invalid sync branch")
	}
	if _, err := branchRequired(ctx, c.Repo, "check-ref-format", "refs/heads/"+c.Branch); err != nil {
		return "", "", err
	}
	tip := func(prefix string) (string, error) {
		ref, err := branchOptional(ctx, c.Repo, "rev-parse", "--verify", "--quiet", prefix+c.Branch)
		if ref == nil {
			return "", err
		}
		return *ref, err
	}
	local, err := tip("refs/heads/")
	if err != nil {
		return "", "", err
	}
	remote, err := tip("refs/remotes/origin/")
	return local, remote, err
}

func (g FriendGit) Integrate(ctx context.Context, c friends.Checkout) (*friends.Stop, error) {
	local, remote, err := syncTips(ctx, c)
	if err != nil || remote == "" || local == remote {
		return nil, err
	}
	if local == "" {
		return nil, syncGit(ctx, c.Repo, "branch", "--", c.Branch, remote)
	}
	ahead, err := workspaceContainsCommit(ctx, c.Repo, remote, local)
	if err != nil || ahead {
		return nil, err
	}
	ff, err := workspaceContainsCommit(ctx, c.Repo, local, remote)
	if err != nil {
		return nil, err
	}
	owner, err := branchRequired(ctx, c.Repo, "for-each-ref", "--format=%(worktreepath)", "refs/heads/"+c.Branch)
	if err != nil {
		return nil, err
	}
	stop := friends.Stop{Worktree: owner, Files: []string{}}
	if owner == "" {
		if ff {
			// Refuse a concurrent commit made after the ancestry check.
			return nil, syncGit(ctx, c.Repo, "update-ref", "-m", "friend sync fast-forward", "refs/heads/"+c.Branch, remote, local)
		}
		dir := filepath.Join(canonicalBranchPath(g.Dir), "sync", syncComponent(c.ID))
		if err := os.MkdirAll(dir, 0700); err != nil {
			return nil, err
		}
		if canonicalBranchPath(dir) != dir {
			return nil, errors.New("unexpected sync scratch path")
		}
		stop.Worktree = filepath.Join(dir, syncComponent(c.Branch))
		stop.Temporary = true
		if _, err := os.Lstat(stop.Worktree); !errors.Is(err, os.ErrNotExist) {
			return nil, errors.New("sync scratch path occupied")
		}
		if err := syncGit(ctx, c.Repo, "worktree", "add", stop.Worktree, c.Branch); err != nil {
			return nil, err
		}
	}
	return g.apply(ctx, c, stop, remote, ff, false)
}

func (g FriendGit) apply(ctx context.Context, c friends.Checkout, stop friends.Stop, remote string, ff, merge bool) (*friends.Stop, error) {
	path := stop.Worktree
	head, err := branchRequired(ctx, path, "symbolic-ref", "HEAD")
	if err != nil || head != "refs/heads/"+c.Branch {
		return nil, errors.New("sync branch changed")
	}
	if state, err := workspaceSyncInProgress(ctx, path); err != nil || state != "" {
		return nil, errors.New("integration already in progress")
	}
	dirty, err := gitPanelRaw(ctx, path, "status", "--porcelain=v1", "-z")
	if err != nil {
		return nil, err
	}
	if dirty != "" {
		return &stop, nil
	}
	args := []string{"rebase", remote}
	if ff {
		args = []string{"merge", "--ff-only", remote}
	} else if merge {
		args = []string{"merge", "--no-edit", remote}
	}
	err = syncGit(ctx, path, args...)
	if err != nil {
		state, checkErr := workspaceSyncInProgress(ctx, path)
		if checkErr != nil {
			return nil, checkErr
		}
		if state != "" {
			stop.Operation = state
			files, readErr := gitPanelRaw(ctx, path, "diff", "--name-only", "--diff-filter=U", "-z")
			if readErr != nil {
				return nil, readErr
			}
			stop.Files = strings.Split(strings.TrimSuffix(files, "\x00"), "\x00")
			if files == "" {
				stop.Files = []string{}
			}
			return &stop, nil
		}
	}
	if stop.Temporary {
		err = errors.Join(err, syncGit(ctx, c.Repo, "worktree", "remove", "--", path))
	}
	return nil, err
}

func (g FriendGit) MergeInstead(ctx context.Context, c friends.Checkout, s friends.Stop) (*friends.Stop, error) {
	_, remote, err := syncTips(ctx, c)
	if err != nil {
		return nil, err
	}
	if remote == "" || s.Operation == "" {
		return nil, errors.New("no stopped integration")
	}
	job := friends.IntegrationCleanup{Repo: c.Repo, Worktree: s.Worktree, LinkID: c.ID, Branch: c.Branch, Operation: s.Operation, Temporary: s.Temporary}
	if err := friendCleanup(ctx, g.Dir, job, true); err != nil {
		return nil, err
	}
	s.Operation = ""
	s.Files = []string{}
	return g.apply(ctx, c, s, remote, false, true)
}

func (g FriendGit) Reconcile(ctx context.Context, c friends.Checkout, s friends.Stop) (bool, bool, error) {
	if _, err := os.Stat(s.Worktree); errors.Is(err, os.ErrNotExist) {
		return true, true, nil
	}
	state, err := workspaceSyncInProgress(ctx, s.Worktree)
	if err != nil || state != "" {
		return false, false, err
	}
	local, remote, err := syncTips(ctx, c)
	if err != nil {
		return false, false, err
	}
	if local == "" || remote == "" {
		return true, true, nil
	}
	resolved, err := workspaceContainsCommit(ctx, c.Repo, remote, local)
	return err == nil, !resolved, err
}

func (g FriendGit) Poll(ctx context.Context, c friends.Checkout, t *friends.Tips, push bool) (bool, error) {
	local, remote, err := syncTips(ctx, c)
	if err != nil {
		return false, err
	}
	if local != t.Local {
		t.Pending = false
		if local != "" && local != remote {
			args := []string{"rev-list", "--count", local, "--not", "--remotes=origin"}
			if remote != "" {
				args = []string{"rev-list", "--count", remote + ".." + local}
			}
			count, err := branchRequired(ctx, c.Repo, args...)
			if err != nil {
				return false, err
			}
			t.Pending = count != "0"
		}
	}
	if push && t.Pending && local != "" {
		dest, err := branchRequired(ctx, c.Repo, "remote", "get-url", "--push", "origin")
		if err != nil {
			return false, err
		}
		if friends.NormalizeOrigin(dest) != friends.NormalizeOrigin(c.Origin) {
			return false, errors.New("sync push destination changed")
		}
		ref := "refs/heads/" + c.Branch
		if err := syncGit(ctx, c.Repo, "push", "origin", ref+":"+ref); err == nil {
			*t = friends.Tips{Local: local, Remote: local}
			return true, nil
		}
	}
	notice := false
	if remote != t.Remote && t.Remote != "" && local != "" && remote != "" {
		caught, err := workspaceContainsCommit(ctx, c.Repo, local, remote)
		if err != nil {
			return false, err
		}
		if caught {
			notice = t.Pending || local == remote
			t.Pending = false
		}
	}
	t.Local, t.Remote = local, remote
	return notice, nil
}
