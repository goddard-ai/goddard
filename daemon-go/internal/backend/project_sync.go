package backend

import (
	"context"
	"encoding/json"
	"errors"
	"strings"
)

// Match the same repository across HTTPS, SSH and Git's scp-like syntax.
func normalizeProjectOrigin(origin string) string {
	s := strings.TrimRight(strings.TrimSpace(origin), "/")
	for _, prefix := range []string{"https://", "http://", "ssh://", "git://"} {
		if rest, ok := strings.CutPrefix(s, prefix); ok {
			s = rest
			break
		}
	}
	if rest, ok := strings.CutPrefix(s, "git@"); ok {
		s = strings.Replace(rest, ":", "/", 1)
	}
	return strings.ToLower(strings.TrimSuffix(strings.TrimRight(s, "/"), ".git"))
}

func projectSyncInfo(ctx context.Context, path string) (string, string, error) {
	if path == "" {
		return "", "", errors.New("invalid project path")
	}
	if err := requireHistoryRepository(ctx, path); err != nil {
		return "", "", err
	}
	origin, err := branchRequired(ctx, path, "remote", "get-url", "origin")
	if err != nil {
		return "", "", err
	}
	branch, err := branchRequired(ctx, path, "symbolic-ref", "--quiet", "--short", "HEAD")
	if err != nil {
		return "", "", errors.New("sync requires a checked-out branch")
	}
	return origin, branch, nil
}

func (b *WorkspaceFileBackend) matchingSyncProject(ctx context.Context, origin string) (string, error) {
	if b.Sessions == nil {
		return "", errors.New("project catalog unavailable")
	}
	projects, _ := b.Sessions.CatalogSnapshot()
	var match string
	for _, project := range projects {
		if project.Temporary || b.SubmissionProjectless != nil && b.SubmissionProjectless.IsProjectlessCatalogPath(project.Path) {
			continue
		}
		candidate, _, err := projectSyncInfo(ctx, project.Path)
		if ctx.Err() != nil {
			return "", ctx.Err()
		}
		if err != nil || normalizeProjectOrigin(candidate) != normalizeProjectOrigin(origin) {
			continue
		}
		if match != "" {
			return "", errors.New("multiple projects have the same origin on this host")
		}
		match = project.Path
	}
	if match == "" {
		return "", errors.New("no project with the same origin on this host")
	}
	return match, nil
}

func (b *WorkspaceFileBackend) projectSync(ctx context.Context, kind string, command json.RawMessage) (json.RawMessage, error) {
	fields, err := exactObject(command, "type", "projectPath", "originUrl", "branch", "checkOnly")
	if err != nil {
		return nil, err
	}
	var path, origin, branch string
	if kind != "pullProjectSync" {
		if err = requiredWorkspaceString(fields, "projectPath", &path); err != nil || path == "" {
			return nil, errors.New("invalid project path")
		}
	}
	if kind == "getProjectSyncInfo" {
		origin, branch, err = projectSyncInfo(ctx, path)
		if err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]string{"type": "projectSyncInfo", "projectPath": path, "originUrl": origin, "branch": branch}})
	}
	if err = requiredWorkspaceString(fields, "originUrl", &origin); err != nil {
		return nil, err
	}
	if err = requiredWorkspaceString(fields, "branch", &branch); err != nil {
		return nil, err
	}
	var checkOnly *bool
	if kind == "pullProjectSync" {
		if json.Unmarshal(fields["checkOnly"], &checkOnly) != nil || checkOnly == nil {
			return nil, errors.New("invalid project sync checkOnly")
		}
		path, err = b.matchingSyncProject(ctx, origin)
		if err != nil {
			return nil, err
		}
	}
	release, err := b.lockWorkspaceIntegration(ctx, path)
	if err != nil {
		return nil, err
	}
	defer release()
	actual, current, err := projectSyncInfo(ctx, path)
	if err != nil {
		return nil, err
	}
	if normalizeProjectOrigin(actual) != normalizeProjectOrigin(origin) || current != branch {
		return nil, errors.New("project origin or checked-out branch changed; select the matching branch and retry")
	}
	ref := "refs/heads/" + branch
	ack := json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`)
	var args []string
	switch kind {
	case "pushProjectSync":
		args = []string{"push", "origin", ref + ":" + ref}
	case "pullProjectSync":
		status, err := branchRequired(ctx, path, "status", "--porcelain", "--untracked-files=normal")
		if err != nil {
			return nil, err
		}
		if status != "" {
			return nil, errors.New("destination working tree is dirty; left unchanged")
		}
		progress, err := workspaceSyncInProgress(ctx, path)
		if err != nil {
			return nil, err
		}
		if progress != "" {
			return nil, errors.New("destination already has an integration in progress")
		}
		if *checkOnly {
			return ack, nil
		}
		args = []string{"-c", "pull.autostash=false", "-c", "merge.autostash=false", "pull", "--ff-only", "--no-rebase", "origin", ref}
	default:
		return nil, errors.New("unknown project sync operation")
	}
	result, err := mutateWorkspaceGit(ctx, path, args...)
	if err != nil {
		return nil, err
	}
	if result.exitCode != 0 {
		return nil, branchGitFailure(result)
	}
	if kind == "pushProjectSync" && b.NotifyPush != nil {
		b.NotifyPush(origin, []string{branch})
	}
	return ack, nil
}
