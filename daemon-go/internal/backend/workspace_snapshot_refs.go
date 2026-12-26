package backend

import (
	"context"
	"encoding/json"
	"errors"
)

func (b *WorkspaceFileBackend) workspaceSnapshotOperation(ctx context.Context, action string, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "cwd", "git_ref")
	if err != nil {
		return nil, err
	}
	var cwd, ref string
	if err := requiredWorkspaceString(fields, "cwd", &cwd); err != nil {
		return nil, err
	}
	if err := requiredWorkspaceString(fields, "git_ref", &ref); err != nil {
		return nil, err
	}
	ctx, cancel := branchContext(ctx)
	defer cancel()
	cwd, release, err := b.checkpointCaptures.acquire(ctx, cwd, true, len(raw))
	if err != nil {
		return nil, err
	}
	defer release()

	switch action {
	case "restoreRef":
		err = restoreWorkspaceSnapshot(ctx, cwd, ref)
	case "deleteRef":
		err = deleteWorkspaceSnapshot(ctx, cwd, ref)
	default:
		err = captureWorkspaceSnapshot(ctx, cwd, ref, action == "captureCommittedRef")
	}
	if err != nil {
		return nil, err
	}
	return workspaceResult(map[string]any{"type": "ack"})
}

func captureWorkspaceSnapshot(ctx context.Context, cwd, ref string, committedOnly bool) error {
	if err := requireHistoryRepository(ctx, cwd); err != nil {
		return err
	}
	if _, err := branchRequired(ctx, cwd, "check-ref-format", ref); err != nil {
		return err
	}
	head, err := resolveHistoryCommit(ctx, cwd, "HEAD")
	if err != nil {
		return err
	}
	var parents []string
	if head != nil {
		parents = []string{*head}
	}
	var tree string
	message := "Goddard worktree snapshot"
	if committedOnly {
		if head == nil {
			return errors.New("a committed archive requires HEAD")
		}
		tree, err = branchRequired(ctx, cwd, "rev-parse", "--verify", *head+"^{tree}")
		message = "Goddard clean archive"
	} else {
		tree, err = workspaceWorkingTree(ctx, cwd, head)
	}
	if err != nil {
		return err
	}
	commit, err := workspaceCheckpointCommit(ctx, cwd, tree, message, parents)
	if err != nil {
		return err
	}
	_, err = branchRequired(ctx, cwd, "update-ref", "--no-deref", "--", ref, commit)
	return err
}

func deleteWorkspaceSnapshot(ctx context.Context, cwd, ref string) error {
	if _, err := branchRequired(ctx, cwd, "check-ref-format", ref); err != nil {
		return err
	}
	_, err := branchRequired(ctx, cwd, "update-ref", "--no-deref", "-d", "--", ref)
	return err
}

func restoreWorkspaceSnapshot(ctx context.Context, cwd, ref string) error {
	commit, err := resolveHistoryCommit(ctx, cwd, ref)
	if err != nil {
		return err
	}
	if commit == nil {
		return errors.New("checkpoint is unavailable")
	}
	head, err := resolveHistoryCommit(ctx, cwd, "HEAD")
	if err != nil {
		return err
	}
	commands := [][]string{
		{"restore", "--source", *commit, "--worktree", "--staged", "--", "."},
		{"clean", "-qfd", "--", "."},
	}
	if head != nil {
		commands = append(commands, []string{"reset", "--quiet", *head, "--", "."})
	}
	for _, args := range commands {
		result, err := mutateWorkspaceGit(ctx, cwd, args...)
		if err != nil {
			return err
		}
		if result.exitCode != 0 {
			return branchGitFailure(result)
		}
	}
	return nil
}
