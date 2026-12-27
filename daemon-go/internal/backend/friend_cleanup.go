package backend

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"unicode"

	"github.com/goddard-ai/goddard/daemon-go/internal/friends"
)

func syncComponent(value string) string {
	cleaned := strings.Map(func(r rune) rune {
		if r == '/' || unicode.IsControl(r) {
			return '-'
		}
		return r
	}, value)
	cleaned = strings.TrimRightFunc(strings.TrimLeft(strings.TrimSpace(cleaned), "."), unicode.IsSpace)
	if cleaned == "" {
		return "sync"
	}
	chars := []rune(cleaned)
	return string(chars[:min(len(chars), 60)])
}

// FriendCleanup handles only worktrees identified by local sync alerts.
// A peer cannot supply a path or request removal of an ordinary checkout.
func FriendCleanup(dir string) func(context.Context, friends.IntegrationCleanup) error {
	return func(ctx context.Context, job friends.IntegrationCleanup) error {
		return friendCleanup(ctx, dir, job, false)
	}
}

func friendCleanup(ctx context.Context, dir string, job friends.IntegrationCleanup, keep bool) error {
	if !filepath.IsAbs(job.Repo) || !filepath.IsAbs(job.Worktree) || job.Branch == "" {
		return errors.New("invalid sync checkout")
	}
	if _, err := os.Lstat(job.Worktree); errors.Is(err, os.ErrNotExist) {
		return nil
	} else if err != nil {
		return err
	}
	path := canonicalBranchPath(job.Worktree)
	if job.Temporary {
		expected := filepath.Join(canonicalBranchPath(dir), "sync", syncComponent(job.LinkID), syncComponent(job.Branch))
		if path != expected || path == canonicalBranchPath(job.Repo) {
			return errors.New("unexpected temporary sync checkout")
		}
	}
	registered, err := registeredWorktrees(ctx, job.Repo)
	if err != nil {
		return err
	}
	if !registered[path] {
		return errors.New("unregistered sync checkout")
	}
	gitDir, err := branchRequired(ctx, path, "rev-parse", "--absolute-git-dir")
	if err != nil {
		return err
	}
	run := func(dir string, args ...string) error {
		result, err := worktreeMutation(ctx, dir, args...)
		if err != nil {
			return err
		}
		if result.exitCode != 0 {
			return branchGitFailure(result)
		}
		return nil
	}
	switch job.Operation {
	case "rebase":
		for _, kind := range []string{"rebase-merge", "rebase-apply"} {
			head, err := os.ReadFile(filepath.Join(gitDir, kind, "head-name"))
			if errors.Is(err, os.ErrNotExist) {
				continue
			}
			if err != nil {
				return err
			}
			if strings.TrimSpace(string(head)) != "refs/heads/"+job.Branch {
				return errors.New("sync rebase belongs to another branch")
			}
			if err = run(path, "rebase", "--abort"); err != nil {
				return err
			}
			break
		}
	case "merge":
		if _, err := os.Stat(filepath.Join(gitDir, "MERGE_HEAD")); err == nil {
			current, err := branchRequired(ctx, path, "symbolic-ref", "HEAD")
			if err != nil {
				return err
			}
			if current != "refs/heads/"+job.Branch {
				return errors.New("sync merge belongs to another branch")
			}
			if err = run(path, "merge", "--abort"); err != nil {
				return err
			}
		} else if !errors.Is(err, os.ErrNotExist) {
			return err
		}
	case "":
	default:
		return errors.New("unknown sync operation")
	}
	if job.Temporary && !keep {
		current, err := branchRequired(ctx, path, "symbolic-ref", "HEAD")
		if err != nil {
			return err
		}
		if current != "refs/heads/"+job.Branch {
			return errors.New("temporary checkout changed branches")
		}
		return run(job.Repo, "worktree", "remove", "--", path)
	}
	return nil
}
