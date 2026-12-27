package backend

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestWorkspaceSubmissionVerifiesBeforeAdvancingQA(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", "/dev/null")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	project := setupWorktreeRepo(t, t.TempDir())
	source := filepath.Join(t.TempDir(), "employee")
	qa := filepath.Join(t.TempDir(), "qa")
	worktreeTestGit(t, project, "worktree", "add", "--detach", source, "feature")
	worktreeTestGit(t, project, "worktree", "add", "-b", "dev", qa, "main")
	if err := os.WriteFile(filepath.Join(source, "more.txt"), []byte("second change\n"), 0600); err != nil {
		t.Fatal(err)
	}
	worktreeTestGit(t, source, "add", "more.txt")
	worktreeTestGit(t, source, "commit", "-m", "More work", "-m", "Test-Plan: verify the second change")
	base := worktreeTestGit(t, qa, "rev-parse", "HEAD")
	worktreeTestGit(t, source, "config", "agent-merge.verify", "exit 4")
	if _, _, err := submitWorkspace(t.Context(), project, source, nil, "dev", nil); err == nil {
		t.Fatal("submission advanced after failed verification")
	}
	if head := worktreeTestGit(t, qa, "rev-parse", "HEAD"); head != base {
		t.Fatal("failed verification moved QA")
	}
	worktreeTestGit(t, source, "config", "agent-merge.verify", "test -f more.txt")
	if _, _, err := submitWorkspace(t.Context(), project, source, nil, "dev", func(_ context.Context) error { return errors.New("permission withdrawn") }); err == nil || !strings.Contains(err.Error(), "permission withdrawn") {
		t.Fatal("submission ignored authorization at promotion")
	}
	if head := worktreeTestGit(t, qa, "rev-parse", "HEAD"); head != base {
		t.Fatal("rejected authorization moved QA")
	}
	sha, landed, err := submitWorkspace(t.Context(), project, source, nil, "dev", nil)
	if err != nil || !landed || sha != worktreeTestGit(t, qa, "rev-parse", "HEAD") {
		t.Fatalf("submission did not advance QA: %v", err)
	}
	if count := worktreeTestGit(t, qa, "rev-list", "--count", base+"..HEAD"); count != "1" {
		t.Fatalf("submission created %s commits, want one squash commit", count)
	}
	message := worktreeTestGit(t, qa, "log", "-1", "--format=%B")
	if !strings.Contains(message, "More work") || !strings.HasSuffix(message, "Test-Plan: verify the second change") {
		t.Fatal("squash omitted original message or test plan")
	}
	again, landed, err := submitWorkspace(t.Context(), project, source, nil, "dev", nil)
	if err != nil || landed || again != sha {
		t.Fatal("retry did not recognize the already submitted commit")
	}
}

func TestAgentMergeSubmitQueuesAndRecordsEmployeeCommit(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", "/dev/null")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	ctx := t.Context()
	root := t.TempDir()
	project := setupWorktreeRepo(t, t.TempDir())
	source := filepath.Join(t.TempDir(), "employee")
	qa := filepath.Join(t.TempDir(), "qa")
	worktreeTestGit(t, project, "worktree", "add", "--detach", source, "feature")
	worktreeTestGit(t, project, "worktree", "add", "-b", "dev", qa, "main")
	worktreeTestGit(t, project, "remote", "add", "origin", "git@github.com:fixture/example.git")
	db := seedHydrationDB(t, root, true, false, false, false)
	defer db.Close()
	if _, err := db.ExecContext(ctx, "UPDATE projects SET path=?, submissions_enabled=1 WHERE id=?", project, fixtureProject); err != nil {
		t.Fatal(err)
	}
	workspace, _ := json.Marshal(map[string]string{"kind": "worktree", "path": source, "name": "employee", "baseBranch": "main"})
	if _, err := db.ExecContext(ctx, "UPDATE sessions SET workspace=?, boss_managed=1 WHERE id=?", string(workspace), fixtureID); err != nil {
		t.Fatal(err)
	}
	live, err := storage.LoadLiveSessions(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	backend := &WorkspaceFileBackend{
		DB: db, Sessions: live, SubmissionDataRoot: root,
		ReadSubmissionSettings: func() ([]byte, error) { return []byte(`{"qa_branch":"dev"}`), nil },
	}
	closeQueue, err := backend.StartLandingQueue(ctx, hub)
	if err != nil {
		t.Fatal(err)
	}
	defer closeQueue()
	req := transport.Request{Command: json.RawMessage(`{"type":"agentMergeSubmit"}`)}
	if _, err := backend.Handle(ctx, req, ""); err == nil {
		t.Fatal("submission accepted a request without a task credential")
	}
	destination, changed := t.TempDir(), t.TempDir()
	for _, dir := range []string{destination, changed} {
		worktreeTestGit(t, dir, "init", "--bare")
	}
	worktreeTestGit(t, project, "remote", "add", "backup", destination)
	backupRPC := func(kind string, target *submitBackupTarget) json.RawMessage {
		t.Helper()
		command := map[string]any{"type": kind, "projectId": fixtureProject}
		if kind == "configureMergeSubmitBackup" {
			command["target"] = target
		}
		raw, _ := json.Marshal(command)
		request := transport.Request{Command: raw}
		if _, err := backend.Handle(ctx, request, fixtureID); err == nil {
			t.Fatal("employee can manage backup settings")
		}
		reply, err := backend.Handle(ctx, request, "")
		if err != nil {
			t.Fatal(err)
		}
		return reply
	}
	var inspect struct {
		Payload struct {
			Project struct {
				QABranch string
				Remotes  []submitBackupRemote
				State    *submitBackupState
			}
		}
	}
	if json.Unmarshal(backupRPC("inspectMergeSubmitBackup", nil), &inspect) != nil || inspect.Payload.Project.QABranch != "dev" || len(inspect.Payload.Project.Remotes) != 2 || inspect.Payload.Project.Remotes[0].Destination != destination {
		t.Fatal("missing backup destination")
	}
	target := submitBackupTarget{QABranch: "dev", Remote: inspect.Payload.Project.Remotes[0], Branch: "review/backup"}
	backupRPC("configureMergeSubmitBackup", &target)
	if worktreeTestGit(t, destination, "for-each-ref") != "" {
		t.Fatal("configuring backup pushed a ref")
	}
	first, err := backend.Handle(ctx, req, fixtureID)
	firstSHA := worktreeTestGit(t, qa, "rev-parse", "HEAD")
	if err != nil || !strings.Contains(string(first), `"status":"pushed"`) || worktreeTestGit(t, destination, "for-each-ref", "--format=%(refname) %(objectname)") != "refs/heads/review/backup "+firstSHA {
		t.Fatalf("initial backup failed: %v", err)
	}
	if err := os.WriteFile(filepath.Join(source, "followup.txt"), []byte("follow up"), 0600); err != nil {
		t.Fatal(err)
	}
	worktreeTestGit(t, source, "add", "followup.txt")
	worktreeTestGit(t, source, "commit", "-m", "Follow up")
	worktreeTestGit(t, project, "remote", "set-url", "--push", "backup", changed)
	got, err := backend.Handle(ctx, req, fixtureID)
	if err != nil || !strings.Contains(string(got), "agentMergeSubmitted") {
		t.Fatalf("queued submission failed: %v", err)
	}
	sha := worktreeTestGit(t, qa, "rev-parse", "HEAD")
	var data string
	if err := db.QueryRowContext(ctx, "SELECT data FROM submitted_commits WHERE sha=?", sha).Scan(&data); err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(data, "https://github.com/fixture/example/commit/"+sha) || !strings.Contains(data, fixtureID) {
		t.Fatal("submission history omitted its task or commit link")
	}

	if sha == firstSHA || !strings.Contains(string(got), `"status":"failed"`) || worktreeTestGit(t, changed, "for-each-ref") != "" {
		t.Fatal("changed destination was not blocked")
	}
	worktreeTestGit(t, project, "remote", "set-url", "--push", "backup", destination)
	backupRPC("configureMergeSubmitBackup", &target)
	worktreeTestGit(t, qa, "commit", "--allow-empty", "-m", "later QA change")
	retry := backupRPC("retryMergeSubmitBackup", nil)
	if !strings.Contains(string(retry), `"status":"pushed"`) || worktreeTestGit(t, destination, "rev-parse", "refs/heads/review/backup") != sha {
		t.Fatal("retry did not push the original submission")
	}
	if json.Unmarshal(backupRPC("inspectMergeSubmitBackup", nil), &inspect) != nil {
		t.Fatal("invalid state")
	}
	state := inspect.Payload.Project.State
	if state == nil || state.Pending != nil || state.LastBackedUp == nil || *state.LastBackedUp != sha {
		t.Fatal("retry did not clear pending state")
	}
	backupRPC("configureMergeSubmitBackup", nil)
	if json.Unmarshal(backupRPC("inspectMergeSubmitBackup", nil), &inspect) != nil || inspect.Payload.Project.State != nil {
		t.Fatal("backup was not disabled")
	}
}

func TestSubmitBackupRemoteRedaction(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", "/dev/null")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	project := setupWorktreeRepo(t, t.TempDir())
	worktreeTestGit(t, project, "remote", "add", "backup", "https://user:example@example.invalid/team/repo?query#fragment")
	remote, err := inspectSubmitRemote(t.Context(), project, "backup")
	if err != nil || remote.Destination != "https://example.invalid/team/repo" {
		t.Fatal("push URL was not redacted")
	}
	worktreeTestGit(t, project, "remote", "set-url", "--add", "backup", "https://example.invalid/other")
	if _, err := inspectSubmitRemote(t.Context(), project, "backup"); err == nil {
		t.Fatal("accepted multiple push destinations")
	}
}
