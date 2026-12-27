package backend

import (
	"context"
	"errors"
	"fmt"
	"regexp"
	"strings"
)

var commitANSI = regexp.MustCompile("\x1b\\[[^@-~]*[@-~]?")

func normalizeCommitMessage(text string) string {
	var subject string
	for _, line := range strings.Split(commitANSI.ReplaceAllString(text, ""), "\n") {
		line = strings.TrimSpace(line)
		if line != "" && line != "```" && !strings.HasPrefix(line, "[tool]") && !strings.HasPrefix(line, "[thinking]") {
			subject = line
		}
	}
	subject = strings.TrimSpace(strings.Trim(subject, "`"))
	for _, prefix := range []string{"Commit message:", "Commit subject:"} {
		if rest, ok := strings.CutPrefix(subject, prefix); ok {
			subject = rest
			break
		}
	}
	subject = strings.Trim(strings.TrimSpace(subject), "\"'`")
	subject = strings.TrimSpace(strings.TrimRight(subject, "."))
	chars := []rune(subject)
	return string(chars[:min(200, len(chars))])
}

func commitCheckout(ctx context.Context, cwd, message string, include bool) error {
	message = normalizeCommitMessage(message)
	if message == "" {
		return errors.New("enter a commit message")
	}
	if include {
		if err := syncGit(ctx, cwd, "add", "-A", "--", "."); err != nil {
			return err
		}
	}
	result, err := worktreeMutation(ctx, cwd, "diff", "--cached", "--quiet", "--")
	if err != nil {
		return err
	}
	switch result.exitCode {
	case 0:
		return errors.New("there are no staged changes to commit")
	case 1:
		return syncGit(ctx, cwd, "commit", "-m", message)
	default:
		return fmt.Errorf("could not inspect staged changes: %w", branchGitFailure(result))
	}
}

func pushCheckout(ctx context.Context, cwd string) error {
	if _, ok := branchGit(ctx, cwd, "rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}"); ok {
		return syncGit(ctx, cwd, "push")
	}
	branch, err := branchRequired(ctx, cwd, "branch", "--show-current")
	if err != nil {
		return err
	}
	if branch == "" {
		return errors.New("cannot push a detached HEAD")
	}
	remotes, err := branchRequired(ctx, cwd, "remote")
	if err != nil {
		return err
	}
	var target string
	for _, remote := range strings.Split(remotes, "\n") {
		if target == "" || remote == "origin" {
			target = remote
		}
	}
	if target == "" {
		return errors.New("no Git remote is configured for this branch")
	}
	return syncGit(ctx, cwd, "push", "--set-upstream", "--", target, branch)
}
