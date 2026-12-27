package backend

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/url"
	"path/filepath"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/boss"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func (b *WorkspaceFileBackend) agentMergeSubmit(ctx context.Context, rpc transport.Request, task string) (json.RawMessage, error) {
	if task == "" {
		return nil, errors.New("merge submit requires an employee task credential")
	}
	if _, err := exactObject(rpc.Command, "type"); err != nil {
		return nil, err
	}
	q := b.landingQueue
	if q == nil || b.DB == nil || b.Sessions == nil {
		return nil, errors.New("merge submit is unavailable")
	}
	request, _, err := b.agentSubmissionRequest(ctx, task)
	if err != nil {
		return nil, err
	}
	source, err := readWorkspaceLandingSource(ctx, request.cwd)
	if err != nil {
		return nil, err
	}
	id, err := runtimeUUID()
	if err != nil {
		return nil, err
	}
	_, entry, err := q.enqueue(id, request, source, nil)
	if err != nil {
		return nil, err
	}
	select {
	case <-ctx.Done():
		return nil, ctx.Err()
	case <-q.ctx.Done():
		return nil, q.ctx.Err()
	case <-entry.done:
	}
	q.mu.Lock()
	defer q.mu.Unlock()
	var result struct {
		Type, SHA, Message string
		Backup             *submitBackupOutcome
	}
	if entry.job.State == "canceled" {
		return nil, errors.New("merge submit was canceled")
	}
	if json.Unmarshal(entry.job.Result, &result) != nil || result.Type != "submitted" {
		if result.Message == "" {
			result.Message = "unexpected merge submit result"
		}
		return nil, errors.New(result.Message)
	}
	payload := map[string]any{"type": "agentMergeSubmitted", "sha": result.SHA}
	if result.Backup != nil {
		payload["backup"] = result.Backup
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": payload})
}

func (b *WorkspaceFileBackend) agentSubmissionRequest(ctx context.Context, task string) (landingRequest, bool, error) {
	var request landingRequest
	role, err := boss.ReadProjectSubmissionRole(ctx, b.DB, task)
	if err != nil {
		return request, false, err
	}
	if role.BossPrincipal() {
		return request, false, errors.New("the boss delegates merge submission to its assigned employee")
	}
	snapshot, err := b.Sessions.Get(task)
	if err != nil {
		return request, false, err
	}
	if snapshot == nil || (len(snapshot["archived_at"]) != 0 && string(snapshot["archived_at"]) != "null") {
		return request, false, errors.New("employee task is missing")
	}
	var workspace struct {
		Kind, Path            string
		BaseBranch, AdoptedBy *string
	}
	if json.Unmarshal(snapshot["workspace"], &workspace) != nil || workspace.Kind != "worktree" || workspace.AdoptedBy != nil {
		return request, false, errors.New("merge submit requires this employee's daemon-managed worktree")
	}
	var projectID string
	var managed bool
	if json.Unmarshal(snapshot["project_id"], &projectID) != nil {
		return request, false, errors.New("employee project is missing")
	}
	_ = json.Unmarshal(snapshot["boss_managed"], &managed)
	projects, _ := b.Sessions.CatalogSnapshot()
	var project storage.Project
	for _, candidate := range projects {
		if candidate.ID == projectID {
			project = candidate
			break
		}
	}
	if project.ID == "" || !project.SubmissionsEnabled {
		return request, false, errors.New("submissions not enabled for this project")
	}
	cwd, err := savedRegisteredWorkspace(ctx, snapshot["workspace"], project.Path, project.Path)
	if err != nil {
		return request, false, err
	}
	repository, err := gitCommonDir(ctx, cwd)
	if err != nil || repository == nil {
		return request, false, errors.New("employee worktree is no longer linked to its recorded project")
	}
	branch, err := b.submissionQABranch(project)
	if err != nil {
		return request, false, err
	}
	if _, err := branchRequired(ctx, cwd, "check-ref-format", "refs/heads/"+branch); err != nil || strings.HasPrefix(branch, "-") {
		return request, false, errors.New("invalid project QA branch")
	}
	request = landingRequest{
		repository: *repository, cwd: cwd, task: task, base: branch, strategy: "rebase", hasBase: true,
		submission: true, projectID: project.ID, projectPath: project.Path,
	}
	if workspace.BaseBranch != nil {
		request.recordedBase = *workspace.BaseBranch
	}
	return request, managed && !role.Planning, nil
}

func (b *WorkspaceFileBackend) executeAgentSubmission(ctx context.Context, entry *landingEntry) (json.RawMessage, error) {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Minute)
	defer cancel()
	req := entry.request
	release, err := b.lockWorkspaceIntegration(ctx, req.cwd)
	if err != nil {
		return nil, err
	}
	defer release()
	current, record, err := b.agentSubmissionRequest(ctx, req.task)
	if err != nil {
		return nil, err
	}
	source, err := readWorkspaceLandingSource(ctx, req.cwd)
	if err != nil {
		return nil, err
	}
	if current != req || source != entry.source {
		return nil, errors.New("worktree changed while queued; run merge submit again")
	}
	var recordedBase *string
	if req.recordedBase != "" {
		recordedBase = &req.recordedBase
	}
	sha, landed, err := submitWorkspace(ctx, req.projectPath, req.cwd, recordedBase, req.base, func(ctx context.Context) error {
		next, _, err := b.agentSubmissionRequest(ctx, req.task)
		if err != nil {
			return err
		}
		if next != req {
			return errors.New("submission settings changed during verification; QA branch was not advanced")
		}
		return nil
	})
	if err != nil {
		return nil, err
	}
	if landed {
		b.recordWorkspaceLand(ctx, req.task, req.cwd, "submitted")
		if record {
			finish, cancel := context.WithTimeout(context.WithoutCancel(ctx), 5*time.Second)
			defer cancel()
			if err := b.recordAgentSubmission(finish, req, sha); err != nil {
				return nil, fmt.Errorf("commit %s landed, but its submission record could not be saved: %w", sha, err)
			}
		}
	}
	result := map[string]any{"type": "submitted", "sha": sha}
	if backup := b.backupAfterSubmit(ctx, req, sha); backup != nil {
		result["backup"] = backup
	}
	return json.Marshal(result)
}

func (b *WorkspaceFileBackend) recordAgentSubmission(ctx context.Context, req landingRequest, sha string) error {
	entries, err := historyMetadata(ctx, req.projectPath, []string{sha}, 0, 1)
	if err != nil {
		return err
	}
	if len(entries) != 1 {
		return errors.New("landed commit metadata is unavailable")
	}
	if err := attachHistoryStats(ctx, req.projectPath, entries); err != nil {
		return err
	}
	entry := entries[0]
	now := time.Now().Unix()
	name := filepath.Base(req.projectPath)
	projects, _ := b.Sessions.CatalogSnapshot()
	for _, project := range projects {
		if project.ID == req.projectID {
			name = project.Name
			break
		}
	}
	record, err := json.Marshal(map[string]any{
		"projectId": req.projectID, "projectName": name, "workspace": req.projectPath,
		"taskId": req.task, "submittedAt": now, "sha": sha, "subject": entry.Subject,
		"body": entry.Body, "additions": entry.Additions, "deletions": entry.Deletions, "webUrl": submissionCommitURL(ctx, req.projectPath, sha),
	})
	if err != nil {
		return err
	}
	_, err = b.DB.ExecContext(ctx, `
		INSERT INTO submitted_commits(project_id,sha,submitted_at,data) VALUES(?,?,?,?)
		ON CONFLICT(project_id,sha) DO UPDATE SET submitted_at=excluded.submitted_at,data=excluded.data
	`, req.projectID, sha, now, record)
	return err
}

func submissionCommitURL(ctx context.Context, cwd, sha string) *string {
	raw, err := branchOptional(ctx, cwd, "config", "--get", "remote.origin.url")
	if err != nil || raw == nil {
		return nil
	}
	var host, path string
	if strings.Contains(*raw, "://") {
		origin, err := url.Parse(*raw)
		if err != nil {
			return nil
		}
		host, path = origin.Hostname(), origin.Path
	} else {
		authority, value, ok := strings.Cut(*raw, ":")
		if !ok {
			return nil
		}
		host, path = authority[strings.LastIndex(authority, "@")+1:], value
	}
	if !strings.EqualFold(host, "github.com") {
		return nil
	}
	parts := strings.FieldsFunc(path, func(r rune) bool { return r == '/' })
	if len(parts) < 2 || strings.TrimSuffix(parts[1], ".git") == "" {
		return nil
	}
	commit := "https://github.com/" + url.PathEscape(parts[0]) + "/" + url.PathEscape(strings.TrimSuffix(parts[1], ".git")) + "/commit/" + sha
	return &commit
}

func (b *WorkspaceFileBackend) submissionQABranch(project storage.Project) (string, error) {
	settings, err := b.ReadSubmissionSettings()
	if err != nil {
		return "", err
	}
	var daemon struct {
		QABranch string `json:"qa_branch"`
	}
	if json.Unmarshal(settings, &daemon) != nil {
		return "", errors.New("invalid daemon settings")
	}
	branch := strings.TrimSpace(daemon.QABranch)
	if project.QABranch != nil && strings.TrimSpace(*project.QABranch) != "" {
		branch = strings.TrimSpace(*project.QABranch)
	}
	if branch == "" {
		branch = "dev"
	}
	return branch, nil
}
