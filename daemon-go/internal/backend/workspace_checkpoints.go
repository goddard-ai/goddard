package backend

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"slices"
	"strings"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

const maxTurnStartParents = 512

type workspaceTurnStartMetadata struct {
	Head   *string           `json:"head"`
	Branch *string           `json:"branch"`
	Refs   map[string]string `json:"refs"`
}

func workspaceTurnRefPrefix(session string) string {
	return "refs/waku/session-" + session + "-turn-"
}

func (b *WorkspaceFileBackend) workspaceCheckpointOperation(ctx context.Context, action string, raw json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(raw, "type", "cwd", "base", "session_id", "turn_count", "history_generation", "git_ref", "untouched", "identity",
		"source_session_id", "target_session_id", "through_turn_count", "retained_turn_count", "previous_turn_count")
	if err != nil {
		return nil, err
	}
	var cwd string
	if err := requiredWorkspaceString(fields, "cwd", &cwd); err != nil {
		return nil, err
	}
	ctx, cancel := branchContext(ctx)
	defer cancel()
	if action == "hasRef" {
		var ref string
		if err := requiredWorkspaceString(fields, "git_ref", &ref); err != nil {
			return nil, err
		}
		value, err := resolveHistoryCommit(ctx, cwd, ref)
		if err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": "bool", "value": value != nil})
	}
	switch action {
	case "copySessionRefs", "deleteTurnRefsAfter", "deleteSessionRefs":
		return b.workspaceCheckpointRefMutation(ctx, cwd, action, len(raw), fields)
	}
	var session string
	if err := requiredWorkspaceString(fields, "session_id", &session); err != nil {
		return nil, err
	}
	session, err = wireuuid.Normalize(session)
	if err != nil {
		return nil, err
	}
	if action == "sessionTurnRefs" {
		refs, err := workspaceSessionTurnRefs(ctx, cwd, session)
		if err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": "turnRefs", "turn_counts": refs})
	}
	var count, generation *uint64
	if json.Unmarshal(fields["turn_count"], &count) != nil || count == nil {
		return nil, errors.New("invalid checkpoint turn count")
	}
	if action == "inspectTurnLand" {
		var base *string
		if raw := fields["base"]; raw != nil && json.Unmarshal(raw, &base) != nil {
			return nil, errors.New("invalid landing base")
		}
		value, err := turnHasUnlandedCommits(ctx, cwd, session, *count, base)
		if err != nil {
			return nil, err
		}
		return workspaceResult(map[string]any{"type": "bool", "value": value})
	}
	if action == "captureTurn" {
		return b.captureTurnEndOperation(ctx, cwd, session, *count, len(raw), fields)
	}
	if raw := fields["history_generation"]; raw != nil && json.Unmarshal(raw, &generation) != nil {
		return nil, errors.New("invalid checkpoint history generation")
	}
	var expected uint64
	if generation != nil {
		expected = *generation
	}
	cwd, release, err := b.checkpointCaptures.acquire(ctx, cwd, false, len(raw))
	if err != nil {
		return nil, err
	}
	defer release()
	if err := b.captureWorkspaceTurnStart(ctx, cwd, session, *count, expected); err != nil {
		return nil, err
	}
	return workspaceResult(map[string]any{"type": "ack"})
}

func workspaceSessionTurnRefs(ctx context.Context, cwd, session string) ([]uint64, error) {
	refs, err := listWorkspaceCheckpointRefs(ctx, cwd, session)
	if err != nil {
		return nil, err
	}
	counts := []uint64{}
	for _, ref := range refs {
		if ref.kind == "" {
			counts = append(counts, ref.count)
		}
	}
	slices.Sort(counts)
	return counts, nil
}

func (b *WorkspaceFileBackend) verifyCheckpointGeneration(ctx context.Context, session string, expected uint64) error {
	var current uint64
	if b.DB != nil {
		err := b.DB.QueryRowContext(ctx, "SELECT history_generation FROM sessions WHERE id = ?", session).Scan(&current)
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return err
		}
	}
	if current != expected {
		return errors.New("starting checkpoint belongs to obsolete task history; refresh this client")
	}
	return nil
}

func (b *WorkspaceFileBackend) captureWorkspaceTurnStart(ctx context.Context, cwd, session string, count, generation uint64) error {
	if err := b.verifyCheckpointGeneration(ctx, session, generation); err != nil {
		return err
	}
	inside, err := gitPanelOptional(ctx, cwd, "rev-parse", "--is-inside-work-tree")
	if err != nil || inside == nil || *inside != "true" {
		return err
	}
	prefix := workspaceTurnRefPrefix(session)
	head, err := resolveHistoryCommit(ctx, cwd, "HEAD")
	if err != nil {
		return err
	}
	if head != nil {
		// Publish the inexpensive marker first, so an interrupted snapshot
		// still leaves a starting revision for a later capture.
		marker := fmt.Sprintf("update %sbase-%d %s\n", prefix, count, *head)
		if err := updateWorkspaceCheckpointRefs(ctx, cwd, marker); err != nil {
			return err
		}
	}
	branch, err := gitPanelOptional(ctx, cwd, "symbolic-ref", "--quiet", "HEAD")
	if err != nil {
		return err
	}
	refs, parents, err := workspaceTurnStartRefs(ctx, cwd, head)
	if err != nil {
		return err
	}
	tree, err := workspaceWorkingTree(ctx, cwd, head)
	if err != nil {
		return err
	}
	metadata, err := json.Marshal(workspaceTurnStartMetadata{Head: head, Branch: branch, Refs: refs})
	if err != nil {
		return err
	}
	commit, err := workspaceCheckpointCommit(ctx, cwd, tree,
		"Goddard turn start snapshot\n\nWaku-Turn-Start: "+string(metadata), parents)
	if err != nil {
		return err
	}
	baselineCount := max(count, 1) - 1
	baseline := fmt.Sprintf("%s%d", prefix, baselineCount)
	old, err := resolveHistoryCommit(ctx, cwd, baseline)
	if err != nil {
		return err
	}
	if err := b.verifyCheckpointGeneration(ctx, session, generation); err != nil {
		return err
	}
	commands := fmt.Sprintf("update %sstart-%d %s\n", prefix, count, commit)
	if old == nil {
		// A concurrent creator of the baseline must never be overwritten.
		commands += fmt.Sprintf("create %s %s\n", baseline, commit)
	}
	return updateWorkspaceCheckpointRefs(ctx, cwd, commands)
}

func workspaceTurnStartRefs(ctx context.Context, cwd string, head *string) (map[string]string, []string, error) {
	data, err := gitPanelRaw(ctx, cwd, "for-each-ref",
		"--format=%(refname)%09%(objecttype)%09%(objectname)%09%(*objecttype)%09%(*objectname)",
		"refs/heads", "refs/remotes", "refs/tags")
	if err != nil {
		return nil, nil, err
	}
	refs := make(map[string]string)
	parents := []string{}
	seen := make(map[string]bool)
	add := func(sha string) {
		if !seen[sha] && len(parents) < maxTurnStartParents {
			parents = append(parents, sha)
			seen[sha] = true
		}
	}
	if head != nil {
		add(*head)
	}
	for _, line := range strings.Split(data, "\n") {
		fields := strings.Split(line, "\t")
		if len(fields) != 5 {
			continue
		}
		switch {
		case fields[1] == "commit":
			refs[fields[0]] = fields[2]
			add(fields[2])
		case fields[3] == "commit":
			refs[fields[0]] = fields[4]
			add(fields[4])
		}
	}
	return refs, parents, nil
}

func workspaceCheckpointCommit(ctx context.Context, cwd, tree, message string, parents []string) (string, error) {
	args := []string{"commit-tree", tree, "-F", "-"}
	for _, sha := range parents {
		args = append(args, "-p", sha)
	}
	options := workspaceGitOptions{
		env: []string{"GIT_AUTHOR_NAME=Goddard", "GIT_AUTHOR_EMAIL=waku@localhost",
			"GIT_COMMITTER_NAME=Goddard", "GIT_COMMITTER_EMAIL=waku@localhost"},
		stdin: strings.NewReader(message),
	}
	return workspaceCheckpointGit(ctx, cwd, options, args...)
}

func updateWorkspaceCheckpointRefs(ctx context.Context, cwd, commands string) error {
	options := workspaceGitOptions{stdin: strings.NewReader(commands)}
	_, err := workspaceCheckpointGit(ctx, cwd, options, "update-ref", "--stdin")
	return err
}

func workspaceCheckpointGit(ctx context.Context, cwd string, options workspaceGitOptions, args ...string) (string, error) {
	result, err := captureWorkspaceGitWithOptions(ctx, cwd, options, -1, branchMetadataLimit, args...)
	if err != nil {
		return "", err
	}
	if result.exitCode != 0 {
		return "", branchGitFailure(result)
	}
	return strings.TrimSpace(string(result.stdout)), nil
}
