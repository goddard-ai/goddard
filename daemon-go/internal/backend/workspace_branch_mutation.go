package backend

import (
	"context"
	"errors"
	"os"
	"os/exec"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/subprocess"
)

// mutateWorkspaceGit drains bounded diagnostic prefixes without aborting a
// successful mutation for verbose output. A timeout is never retried: Git may
// already have changed the checkout when its outcome becomes uncertain.
func mutateWorkspaceGit(ctx context.Context, cwd string, args ...string) (workspaceGitResult, error) {
	return runWorkspaceMutation(ctx, cwd, exec.CommandContext(ctx, "git", args...))
}

func runWorkspaceMutation(ctx context.Context, cwd string, cmd *exec.Cmd) (workspaceGitResult, error) {
	var result workspaceGitResult

	cmd.Dir = cwd
	if cmd.Env == nil {
		cmd.Env = os.Environ()
	}
	cmd.WaitDelay = time.Second
	stdout, stderr := &gitDiagnostic{}, &gitDiagnostic{}
	cmd.Stdout = stdout
	cmd.Stderr = stderr
	prepareProjectCommand(cmd)
	label := "sh:-c"
	if len(cmd.Args) > 0 && cmd.Args[0] == "git" {
		label = "git"
		if len(cmd.Args) > 1 {
			switch cmd.Args[1] {
			case "add", "branch", "checkout", "commit", "fetch", "merge", "push", "rebase", "reset", "restore", "switch", "update-ref", "worktree", "-c":
				label += ":" + cmd.Args[1]
			}
		}
	}
	err := subprocess.Run(ctx, cmd, label)
	result.stdout = stdout.data
	result.stderr = stderr.data
	if ctx.Err() != nil {
		return result, ctx.Err()
	}
	if errors.Is(err, exec.ErrWaitDelay) {
		killProjectCommand(cmd)
		return result, err
	}
	if err != nil {
		var exit *exec.ExitError
		if errors.As(err, &exit) {
			result.exitCode = exit.ExitCode()
			return result, nil
		}
		return result, err
	}
	return result, nil
}

func checkoutWorkspaceBranch(ctx context.Context, cwd, branch string, create bool) (*branchSnapshot, error) {
	if create {
		branch = strings.TrimSpace(branch)
		if branch == "" {
			return nil, errors.New("enter a branch name")
		}
		validation, cancel := context.WithTimeout(ctx, 30*time.Second)
		_, err := branchRequired(validation, cwd, "check-ref-format", "--branch", branch)
		cancel()
		if err != nil {
			return nil, err
		}
	}
	args := []string{"switch", "--", branch}
	if create {
		args = []string{"switch", "-c", branch}
	}
	mutation, cancel := context.WithTimeout(ctx, 120*time.Second)
	result, err := mutateWorkspaceGit(mutation, cwd, args...)
	cancel()
	if err != nil {
		return nil, err
	}
	if result.exitCode != 0 {
		return nil, branchGitFailure(result)
	}
	inspection, stop := branchContext(ctx)
	defer stop()
	snapshot, err := inspectBranches(inspection, cwd)
	if err != nil {
		return nil, err
	}
	if snapshot == nil {
		return nil, errors.New("the workspace is no longer a Git repository")
	}
	return snapshot, nil
}
