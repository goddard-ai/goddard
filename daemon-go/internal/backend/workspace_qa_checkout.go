package backend

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"reflect"
	"strings"
)

func qaJournal(ctx context.Context, cwd string) (string, *qaCheckout, error) {
	dir, err := branchRequired(ctx, cwd, "rev-parse", "--absolute-git-dir")
	if err != nil {
		return "", nil, err
	}
	path := filepath.Join(dir, "goddard-qa-checkout.json")
	raw, err := os.ReadFile(path)
	if os.IsNotExist(err) {
		return path, nil, nil
	}
	if err != nil {
		return "", nil, err
	}
	saved, err := decodeQA(raw)
	return path, saved, err
}

func qaClean(ctx context.Context, cwd, message string) error {
	status, err := branchRequired(ctx, cwd, "status", "--porcelain", "--untracked-files=all")
	if err != nil {
		return err
	}
	if status != "" {
		return errors.New(message)
	}
	return nil
}

func (q *qaCheckout) borrow(ctx context.Context, cwd string) (*qaCheckout, error) {
	path, saved, err := qaJournal(ctx, cwd)
	if err != nil {
		return nil, err
	}
	if saved != nil {
		if err := saved.unchanged(ctx, cwd); err != nil {
			return nil, err
		}
		if saved.Branch != q.Branch || saved.Commit.SHA != q.Commit.SHA {
			return nil, errors.New("finish the existing QA session before testing another commit")
		}
		return saved, nil
	}
	if err := qaClean(ctx, cwd, "commit or move local changes before using this checkout for QA"); err != nil {
		return nil, err
	}
	head, err := branchRequired(ctx, cwd, "rev-parse", "HEAD")
	if err != nil {
		return nil, err
	}
	q.OriginalHead = &head
	q.OriginalBranch, err = branchOptional(ctx, cwd, "symbolic-ref", "--quiet", "HEAD")
	if err != nil {
		return nil, err
	}
	q.Worktree = createdWorktree{Path: canonicalBranchPath(cwd), Name: "Primary checkout"}
	// Claim the primary checkout across daemons before detaching. Keep the
	// journal if cancellation leaves the outcome of checkout uncertain.
	file, err := os.OpenFile(path, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0600)
	if err != nil {
		return nil, err
	}
	err = json.NewEncoder(file).Encode(q)
	if err == nil {
		err = file.Sync()
	}
	if closeErr := file.Close(); err == nil {
		err = closeErr
	}
	if err != nil {
		return nil, err
	}
	if err := syncGit(ctx, cwd, "checkout", "--no-overwrite-ignore", "--detach", q.Commit.SHA); err != nil {
		if current, ok := branchGit(ctx, cwd, "rev-parse", "HEAD"); ok && current == head {
			if ref, e := branchOptional(ctx, cwd, "symbolic-ref", "--quiet", "HEAD"); e == nil && reflect.DeepEqual(ref, q.OriginalBranch) {
				_ = os.Remove(path)
			}
		}
		return nil, err
	}
	return q, nil
}

func (q *qaCheckout) unchanged(ctx context.Context, cwd string) error {
	if canonicalBranchPath(cwd) != canonicalBranchPath(q.Worktree.Path) {
		return errors.New("QA worktree identity changed")
	}
	head, err := branchRequired(ctx, cwd, "rev-parse", "HEAD")
	if err != nil {
		return err
	}
	if head != q.Commit.SHA {
		return errors.New("the QA checkout's commit changed; start a fresh QA session")
	}
	current, err := branchOptional(ctx, cwd, "symbolic-ref", "--quiet", "HEAD")
	if err != nil {
		return err
	}
	if current != nil {
		return errors.New("the QA checkout must remain detached")
	}
	if err := qaClean(ctx, cwd, "the QA checkout has changes; submit corrections through the QA branch and test them in a fresh session"); err != nil {
		return err
	}
	return qaSoleParent(ctx, cwd, head, q.BaseSHA)
}

func (q *qaCheckout) finish(ctx context.Context, cwd string) error {
	if q.OriginalHead == nil {
		if err := q.unchanged(ctx, cwd); err != nil {
			return err
		}
		return removeWorktree(ctx, cwd, false)
	}
	path, saved, err := qaJournal(ctx, cwd)
	if err != nil {
		return err
	}
	if saved != nil && (saved.Commit.SHA != q.Commit.SHA || !reflect.DeepEqual(saved.OriginalHead, q.OriginalHead) || !reflect.DeepEqual(saved.OriginalBranch, q.OriginalBranch) || !reflect.DeepEqual(saved.Session, q.Session)) {
		return errors.New("QA recovery identity changed")
	}
	if canonicalBranchPath(cwd) != canonicalBranchPath(q.Worktree.Path) {
		return errors.New("QA checkout identity changed")
	}
	current, err := branchOptional(ctx, cwd, "symbolic-ref", "--quiet", "HEAD")
	if err != nil {
		return err
	}
	head, err := branchRequired(ctx, cwd, "rev-parse", "HEAD")
	if err != nil {
		return err
	}
	if head == *q.OriginalHead && reflect.DeepEqual(current, q.OriginalBranch) {
		if err := qaClean(ctx, cwd, "restored checkout has changes; preserve it for recovery"); err != nil {
			return err
		}
		if saved != nil {
			return os.Remove(path)
		}
		return nil
	}
	if saved == nil {
		return errors.New("QA recovery record missing; checkout preserved")
	}
	if err := q.unchanged(ctx, cwd); err != nil {
		return err
	}
	args := []string{"checkout", "--no-overwrite-ignore"}
	if q.OriginalBranch != nil {
		name, ok := strings.CutPrefix(*q.OriginalBranch, "refs/heads/")
		if !ok || name == "" || strings.HasPrefix(name, "-") {
			return errors.New("invalid original branch")
		}
		tip, err := branchRequired(ctx, cwd, "rev-parse", "--verify", "--end-of-options", *q.OriginalBranch)
		if err != nil {
			return err
		}
		if tip != *q.OriginalHead {
			return errors.New("original branch moved; checkout preserved for recovery")
		}
		args = append(args, name)
	} else {
		tip, err := resolveHistoryCommit(ctx, cwd, *q.OriginalHead)
		if err != nil || tip == nil || *tip != *q.OriginalHead {
			return errors.New("invalid original head")
		}
		args = append(args, "--detach", *tip)
	}
	if err := syncGit(ctx, cwd, args...); err != nil {
		return err
	}
	return os.Remove(path)
}
