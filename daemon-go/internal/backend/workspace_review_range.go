package backend

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type reviewTurn struct {
	SessionID string  `json:"session_id"`
	TurnID    string  `json:"turn_id"`
	TurnCount *uint64 `json:"turn_count"`
}

func workspaceReviewRange(ctx context.Context, cwd string, raw json.RawMessage) (any, string, string, error) {
	var source string
	if err := json.Unmarshal(raw, &source); err != nil {
		turn, from, to, err := workspaceReviewTurnRange(ctx, cwd, raw)
		return turn, from, to, err
	}
	switch source {
	case "uncommitted", "unstaged", "staged", "committed", "branch":
	default:
		return nil, "", "", errors.New("invalid review diff source")
	}
	head, err := resolveHistoryCommit(ctx, cwd, "HEAD")
	if err != nil {
		return nil, "", "", err
	}
	headTreeish := ""
	if head != nil {
		headTreeish = *head
	} else {
		headTreeish, err = workspaceEmptyTree(ctx, cwd)
		if err != nil {
			return nil, "", "", err
		}
	}

	from, to := headTreeish, headTreeish
	switch source {
	case "unstaged":
		from, err = workspaceIndexTree(ctx, cwd, headTreeish, head != nil)
	case "committed", "branch":
		from, err = workspaceReviewBranchBase(ctx, cwd, headTreeish, head != nil)
	}
	if err != nil {
		return nil, "", "", err
	}
	switch source {
	case "staged":
		to, err = workspaceIndexTree(ctx, cwd, headTreeish, head != nil)
	case "uncommitted", "unstaged", "branch":
		to, err = workspaceWorkingTree(ctx, cwd, head)
	}
	return source, from, to, err
}

func workspaceReviewTurnRange(ctx context.Context, cwd string, raw json.RawMessage) (any, string, string, error) {
	fields, err := exactObject(raw, "lastTurn")
	if err != nil {
		return nil, "", "", err
	}
	turnFields, err := exactObject(fields["lastTurn"], "session_id", "turn_id", "turn_count")
	if err != nil {
		return nil, "", "", errors.New("invalid last turn")
	}
	var turn reviewTurn
	if json.Unmarshal(fields["lastTurn"], &turn) != nil || turnFields["turn_count"] == nil || turn.TurnCount == nil {
		return nil, "", "", errors.New("invalid last turn count")
	}
	turn.SessionID, err = wireuuid.Normalize(turn.SessionID)
	if err != nil {
		return nil, "", "", err
	}
	turn.TurnID, err = wireuuid.Normalize(turn.TurnID)
	if err != nil {
		return nil, "", "", err
	}
	count := *turn.TurnCount
	if count == 0 {
		return nil, "", "", errors.New("the first checkpoint is a baseline, not a completed turn")
	}
	prefix := workspaceTurnRefPrefix(turn.SessionID)
	var from *string
	for _, ref := range []string{fmt.Sprintf("%sdiff-%d", prefix, count), fmt.Sprintf("%sstart-%d", prefix, count), fmt.Sprintf("%s%d", prefix, count-1)} {
		from, err = resolveHistoryCommit(ctx, cwd, ref)
		if err != nil {
			return nil, "", "", err
		}
		if from != nil {
			break
		}
	}
	if from == nil {
		return nil, "", "", errors.New("the turn's starting checkpoint is unavailable")
	}
	to, err := resolveHistoryCommit(ctx, cwd, fmt.Sprintf("%s%d", prefix, count))
	if err != nil {
		return nil, "", "", err
	}
	if to == nil {
		return nil, "", "", errors.New("the turn's ending checkpoint is unavailable")
	}
	return map[string]reviewTurn{"lastTurn": turn}, *from, *to, nil
}

func workspaceEmptyTree(ctx context.Context, cwd string) (string, error) {
	return branchRequired(ctx, cwd, "hash-object", "-t", "tree", "--stdin")
}

func workspaceIndexTree(ctx context.Context, cwd, head string, hasHead bool) (string, error) {
	tree, result, err := branchGitResult(ctx, cwd, "write-tree")
	if err != nil {
		return "", err
	}
	if result.exitCode == 0 && tree != "" {
		return tree, nil
	}
	if !hasHead {
		return head, nil // The unborn worktree has an empty base.
	}
	return "", branchGitFailure(result)
}

// Build a tree using a private Git index seeded from HEAD. The real index and
// working files stay intact, and Git applies its own excludes to new paths.
func workspaceWorkingTree(ctx context.Context, cwd string, head *string) (string, error) {
	dir, err := os.MkdirTemp("", "goddard-review-index-*")
	if err != nil {
		return "", err
	}
	defer os.RemoveAll(dir)
	index := filepath.Join(dir, "index")
	git := func(args ...string) (string, error) {
		result, err := captureWorkspaceGitWithOptions(ctx, cwd, workspaceGitOptions{env: []string{"GIT_INDEX_FILE=" + index}}, -1, branchMetadataLimit, args...)
		if err != nil {
			return "", err
		}
		if result.exitCode != 0 {
			return "", branchGitFailure(result)
		}
		return strings.TrimSpace(string(result.stdout)), nil
	}
	if head != nil {
		if _, err := git("read-tree", *head); err != nil {
			return "", err
		}
	}
	if _, err := git("add", "-A", "--", "."); err != nil {
		return "", err
	}
	return git("write-tree")
}

func workspaceReviewBranchBase(ctx context.Context, cwd, head string, hasHead bool) (string, error) {
	if !hasHead {
		return head, nil
	}
	metadata, err := inspectBranchMetadata(ctx, cwd, false)
	if err != nil {
		return "", err
	}
	if metadata == nil {
		return "", errors.New("workspace is not a Git repository")
	}
	otherBranch := func(name string) bool {
		return metadata.Current == nil || name != *metadata.Current
	}
	base := ""
	if metadata.DefaultBranch != nil && otherBranch(*metadata.DefaultBranch) {
		base = *metadata.DefaultBranch
	} else {
		for _, candidate := range []string{"main", "master"} {
			for _, branch := range metadata.Branches {
				if branch.Name == candidate && otherBranch(candidate) {
					base = candidate
					break
				}
			}
			if base != "" {
				break
			}
		}
	}
	if base == "" {
		return head, nil
	}
	mergeBase, err := branchRequired(ctx, cwd, "merge-base", head, "refs/heads/"+base)
	if err != nil {
		return "", err
	}
	if mergeBase == "" {
		return head, nil
	}
	return mergeBase, nil
}
