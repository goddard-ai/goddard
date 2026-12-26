package backend

import (
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
)

// submitWorkspace advances exactly one QA checkout after integrating and
// verifying the source. The caller holds the repository integration permit.
func submitWorkspace(ctx context.Context, project, source string, recordedBase *string, branch string, authorizePromotion func(context.Context) error) (string, bool, error) {
	common, err := gitCommonDir(ctx, project)
	if err != nil {
		return "", false, err
	}
	sourceCommon, err := gitCommonDir(ctx, source)
	if err != nil {
		return "", false, err
	}
	if common == nil || sourceCommon == nil || *common != *sourceCommon {
		return "", false, errors.New("employee worktree is no longer linked to its recorded project")
	}
	ref := "refs/heads/" + branch
	target, err := branchRequired(ctx, project, "rev-parse", "--verify", ref)
	if err != nil {
		return "", false, err
	}
	if err := verifySubmissionCheckout(ctx, source, "all"); err != nil {
		return "", false, err
	}
	sourceBranch, err := gitPanelOptional(ctx, source, "symbolic-ref", "--quiet", "HEAD")
	if err != nil {
		return "", false, err
	}
	if sourceBranch != nil && *sourceBranch == ref {
		return "", false, errors.New("the submitting worktree is itself checked out on the QA branch; detach it before submitting")
	}
	already, err := workspaceContainsCommit(ctx, source, "HEAD", target)
	if err != nil {
		return "", false, err
	}
	if already {
		return target, false, nil
	}
	containsTarget, err := workspaceContainsCommit(ctx, source, target, "HEAD")
	if err != nil {
		return "", false, err
	}
	if !containsTarget {
		args := []string{"rebase", "--no-autostash", target}
		if recordedBase != nil {
			oldBase, err := resolveHistoryCommit(ctx, source, *recordedBase)
			if err != nil {
				return "", false, err
			}
			if oldBase != nil {
				fork, err := gitPanelOptional(ctx, source, "merge-base", "HEAD", *oldBase)
				if err != nil {
					return "", false, err
				}
				if fork != nil && *fork != "" {
					args = []string{"rebase", "--no-autostash", "--onto", target, *fork}
				}
			}
		}
		if err := submitGitMutation(ctx, source, args...); err != nil {
			return "", false, err
		}
	}
	if err := squashWorkspaceSubmission(ctx, source, target); err != nil {
		return "", false, err
	}
	head, err := branchRequired(ctx, source, "rev-parse", "--verify", "HEAD")
	if err != nil {
		return "", false, err
	}
	if head == target {
		return target, false, nil
	}
	if err := verifyWorkspaceSubmission(ctx, source, target, head); err != nil {
		return "", false, err
	}
	if err := verifySubmissionSource(ctx, source, head); err != nil {
		return "", false, err
	}
	qa, err := submissionQACheckout(ctx, project, ref)
	if err != nil {
		return "", false, err
	}
	if err := verifySubmissionCheckout(ctx, qa, "no"); err != nil {
		return "", false, err
	}
	actualBranch, err := branchRequired(ctx, qa, "symbolic-ref", "HEAD")
	if err != nil {
		return "", false, err
	}
	actualHead, err := branchRequired(ctx, qa, "rev-parse", "--verify", "HEAD")
	if err != nil {
		return "", false, err
	}
	if actualBranch != ref || actualHead != target {
		return "", false, errors.New("the QA checkout changed during submission; nothing was landed")
	}
	if authorizePromotion != nil {
		if err := authorizePromotion(ctx); err != nil {
			return "", false, err
		}
	}
	if err := verifySubmissionSource(ctx, source, head); err != nil {
		return "", false, err
	}
	if err := submitGitMutation(ctx, qa, "merge", "--no-autostash", "--ff-only", head); err != nil {
		return "", false, fmt.Errorf("could not fast-forward the QA checkout: %w", err)
	}
	landed, err := branchRequired(ctx, qa, "rev-parse", "--verify", "HEAD")
	if err != nil {
		return "", false, err
	}
	if landed != head {
		return "", false, errors.New("the QA checkout did not fast-forward to the submitted commit")
	}
	return head, true, nil
}

func submissionQACheckout(ctx context.Context, project, ref string) (string, error) {
	raw, err := gitPanelRaw(ctx, project, "worktree", "list", "--porcelain", "-z")
	if err != nil {
		return "", err
	}
	var current, checkout string
	for _, field := range strings.Split(raw, "\x00") {
		if path, ok := strings.CutPrefix(field, "worktree "); ok {
			current = path
		} else if field == "branch "+ref && current != "" {
			if checkout != "" {
				return "", errors.New("the configured QA branch is checked out in multiple worktrees")
			}
			checkout = current
		}
	}
	if checkout == "" {
		return "", errors.New("no checked-out worktree owns the configured QA branch")
	}
	return checkout, nil
}

func verifySubmissionCheckout(ctx context.Context, cwd, untracked string) error {
	status, err := branchRequired(ctx, cwd, "status", "--porcelain=v1", "--untracked-files="+untracked)
	if err != nil {
		return err
	}
	if status != "" {
		return fmt.Errorf("merge submit requires a clean checkout at %s: %s", cwd, status)
	}
	dir, err := branchRequired(ctx, cwd, "rev-parse", "--absolute-git-dir")
	if err != nil {
		return err
	}
	for _, marker := range []string{"rebase-merge", "rebase-apply", "MERGE_HEAD", "CHERRY_PICK_HEAD"} {
		if _, err := os.Stat(filepath.Join(dir, marker)); !errors.Is(err, os.ErrNotExist) {
			if err != nil {
				return err
			}
			return errors.New("finish or abort the active Git operation before submitting")
		}
	}
	return nil
}

func verifySubmissionSource(ctx context.Context, cwd, expected string) error {
	head, err := branchRequired(ctx, cwd, "rev-parse", "--verify", "HEAD")
	if err != nil {
		return err
	}
	if head != expected {
		return errors.New("verification changed HEAD; QA branch was not advanced")
	}
	return verifySubmissionCheckout(ctx, cwd, "all")
}

func verifyWorkspaceSubmission(ctx context.Context, cwd, base, head string) error {
	if _, err := branchRequired(ctx, cwd, "diff", "--check", base+".."+head); err != nil {
		return err
	}
	config, err := gitPanelOptional(ctx, cwd, "config", "--null", "--get-all", "agent-merge.verify")
	if err != nil || config == nil {
		return err
	}
	for _, command := range strings.Split(*config, "\x00") {
		if command == "" {
			continue
		}
		cmd := exec.CommandContext(ctx, "sh", "-c", command)
		if runtime.GOOS == "windows" {
			cmd = exec.CommandContext(ctx, "cmd", "/C", command)
		}
		result, err := runWorkspaceMutation(ctx, cwd, cmd)
		if err != nil {
			return err
		}
		if result.exitCode != 0 {
			return fmt.Errorf("submission verification failed: %w", branchGitFailure(result))
		}
		if err := verifySubmissionSource(ctx, cwd, head); err != nil {
			return err
		}
	}
	return nil
}

func squashWorkspaceSubmission(ctx context.Context, cwd, target string) error {
	output, err := gitPanelRaw(ctx, cwd, "log", "--format=%B%x00", "--reverse", target+"..HEAD")
	if err != nil {
		return err
	}
	var messages, plans []string
	for _, message := range strings.Split(output, "\x00") {
		message = strings.TrimSpace(message)
		if message == "" {
			continue
		}
		messages = append(messages, message)
		for _, line := range strings.Split(message, "\n") {
			if line = strings.TrimSpace(line); strings.HasPrefix(line, "Test-Plan:") {
				plans = append(plans, line)
			}
		}
	}
	if len(messages) < 2 {
		return nil
	}
	subject, body, _ := strings.Cut(messages[0], "\n")
	message := subject
	if body = strings.TrimSpace(body); body != "" {
		message += "\n\n" + body
	}
	for _, original := range messages[1:] {
		message += "\n\n---\n\n" + original
	}
	if len(plans) > 0 {
		message += "\n\n" + strings.Join(plans, "\n") + "\n"
	}
	if err := submitGitMutation(ctx, cwd, "reset", "--soft", target); err != nil {
		return err
	}
	cmd := exec.CommandContext(ctx, "git", "commit", "--cleanup=verbatim", "-F", "-")
	cmd.Stdin = strings.NewReader(message)
	result, err := runWorkspaceMutation(ctx, cwd, cmd)
	if err != nil {
		return err
	}
	if result.exitCode != 0 {
		return branchGitFailure(result)
	}
	return nil
}

func submitGitMutation(ctx context.Context, cwd string, args ...string) error {
	result, err := mutateWorkspaceGit(ctx, cwd, args...)
	if err != nil {
		return err
	}
	if result.exitCode != 0 {
		return branchGitFailure(result)
	}
	return nil
}
