package backend

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

const (
	hydratedPatchLimit = 32 * 1024 * 1024
	reviewWireLimit    = transport.MaxWireMessageBytes - 64*1024
)

type reviewDiffData struct {
	Source          any    `json:"source"`
	Numstat         string `json:"numstat"`
	Patch           string `json:"patch"`
	CompleteContext bool   `json:"completeContext"`
}

func workspaceDiffOperation(ctx context.Context, action string, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "cwd", "path", "staged", "sha", "source")
	if err != nil {
		return nil, err
	}
	var cwd string
	if err := requiredWorkspaceString(fields, "cwd", &cwd); err != nil {
		return nil, err
	}
	ctx, cancel := branchContext(ctx)
	defer cancel()
	if err := requireHistoryRepository(ctx, cwd); err != nil {
		return nil, err
	}

	var source any = "commit"
	noIndex := false
	var tail []string
	switch action {
	case "collectReviewDiff":
		var from, to string
		source, from, to, err = workspaceReviewRange(ctx, cwd, fields["source"])
		if err != nil {
			return nil, err
		}
		tail = []string{"--no-renames", from, to, "--", "."}
	case "commitDiff":
		var sha string
		if err := requiredWorkspaceString(fields, "sha", &sha); err != nil {
			return nil, err
		}
		to, err := resolveHistoryCommit(ctx, cwd, sha)
		if err != nil {
			return nil, err
		}
		if to == nil {
			return nil, errors.New("unknown commit")
		}
		parent, err := resolveHistoryCommit(ctx, cwd, *to+"^")
		if err != nil {
			return nil, err
		}
		var from string
		if parent == nil {
			// Compute the repository's empty tree ID, including for SHA-256 repos.
			from, err = workspaceEmptyTree(ctx, cwd)
			if err != nil {
				return nil, err
			}
		} else {
			from = *parent
		}
		tail = []string{"--no-renames", from, *to, "--", "."}
	default:
		var path string
		if err := requiredWorkspaceString(fields, "path", &path); err != nil {
			return nil, err
		}
		if _, err := workspaceFilePath(cwd, path); err != nil {
			return nil, err
		}
		var staged *bool
		if json.Unmarshal(fields["staged"], &staged) != nil || staged == nil {
			return nil, errors.New("invalid file diff index selection")
		}
		if *staged {
			source = "staged"
			tail = []string{"--cached", "--", path}
		} else {
			source = "unstaged"
			tracked, err := gitPanelRaw(ctx, cwd, "--literal-pathspecs", "ls-files", "-z", "--", path)
			if err != nil {
				return nil, err
			}
			noIndex = tracked == ""
			tail = []string{"--", path}
			if noIndex {
				tail = []string{"--no-index", "--", "/dev/null", path}
			}
		}
	}
	collect := func(mode string, limit int) (string, error) {
		args := []string{"--literal-pathspecs", "-c", "core.quotePath=false", "diff", "--no-ext-diff", "--no-color", mode}
		result, err := captureWorkspaceGit(ctx, cwd, -1, limit, append(args, tail...)...)
		if err != nil {
			return "", err
		}
		if result.exitCode != 0 && !(noIndex && result.exitCode == 1) {
			return "", branchGitFailure(result)
		}
		return strings.ToValidUTF8(string(result.stdout), "�"), nil
	}
	return boundedWorkspaceDiff(source, collect)
}

func boundedWorkspaceDiff(source any, collect func(string, int) (string, error)) (json.RawMessage, error) {
	numstat, err := collect("--numstat", branchMetadataLimit)
	if err != nil {
		return nil, err
	}
	data := reviewDiffData{Source: source, Numstat: numstat, CompleteContext: true}
	data.Patch, err = collect("--unified=2147483647", hydratedPatchLimit)
	if err != nil && !errors.Is(err, errWorkspaceGitOutputLimit) {
		return nil, err
	}
	if err == nil && workspaceDiffFits(data) {
		return encodeWorkspaceDiff(data)
	}
	data.Patch = ""
	data.CompleteContext = false
	data.Patch, err = collect("--unified=3", hydratedPatchLimit)
	if err != nil {
		return nil, fmt.Errorf("Git diff is too large to preview or could not be read: %w", err)
	}
	if !workspaceDiffFits(data) {
		return nil, errors.New("Git diff is too large to preview; open individual changed files")
	}
	return encodeWorkspaceDiff(data)
}

// Count the bytes added by encoding/json without allocating an escaped copy
// of a patch that may already exceed the transport limit.
func workspaceDiffFits(data reviewDiffData) bool {
	empty, _ := encodeWorkspaceDiff(reviewDiffData{Source: data.Source, CompleteContext: data.CompleteContext})
	budget := reviewWireLimit - len(empty) - len(data.Patch) - len(data.Numstat)
	for _, value := range []string{data.Patch, data.Numstat} {
		for _, r := range value {
			switch {
			case r == '\u2028' || r == '\u2029':
				budget -= 3 // Three UTF-8 bytes become a six-byte escape.
			case r == '\n' || r == '\r' || r == '\t' || r == '\b' || r == '\f' || r == '\\' || r == '"':
				budget--
			case r < ' ' || r == '<' || r == '>' || r == '&':
				budget -= 5
			}
			if budget < 0 {
				return false
			}
		}
	}
	return budget >= 0
}

func encodeWorkspaceDiff(data reviewDiffData) (json.RawMessage, error) {
	return workspaceResult(map[string]any{"type": "reviewDiff", "data": data})
}
