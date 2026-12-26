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
}
