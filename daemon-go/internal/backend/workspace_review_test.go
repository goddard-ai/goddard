package backend

import (
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func reviewFixture(t *testing.T) (string, string, []string) {
	t.Helper()
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	root := t.TempDir()
	origin := filepath.Join(root, "remote.git")
	worktreeTestGit(t, root, "init", "--bare", "-b", "main", origin)
	worktreeTestGit(t, root, "clone", origin, "reviewer")
	repo := filepath.Join(root, "reviewer")
	worktreeTestGit(t, repo, "config", "user.name", "Fixture")
	worktreeTestGit(t, repo, "config", "user.email", "review@example.invalid")
	worktreeTestGit(t, repo, "commit", "--allow-empty", "-m", "base")
	worktreeTestGit(t, repo, "push", "origin", "main")
	worktreeTestGit(t, repo, "remote", "set-head", "origin", "main")
	worktreeTestGit(t, repo, "switch", "-c", "dev")
	var shas []string
	for _, name := range []string{"plain", "planned", "Cargo.toml", "tail"} {
		if err := os.WriteFile(filepath.Join(repo, name), []byte("fixture\n"), 0600); err != nil {
			t.Fatal(err)
		}
		worktreeTestGit(t, repo, "add", name)
		args := []string{"commit", "-m", name}
		if name == "planned" {
			args = append(args, "-m", "test-plan: first\nTest-Plan: second")
		}
		worktreeTestGit(t, repo, args...)
		shas = append(shas, worktreeTestGit(t, repo, "rev-parse", "HEAD"))
	}
	worktreeTestGit(t, repo, "push", "origin", "dev")
	return repo, origin, shas
}

func TestWorkspaceReviewQueue(t *testing.T) {
	repo, origin, sha := reviewFixture(t)
	var changed []bool
	b := &WorkspaceFileBackend{NotifyReview: func(url string, notes bool) {
		if url != origin {
			t.Fatal("wrong remote")
		}
		changed = append(changed, notes)
	}}
	call := func(action, commit string) reviewQueue {
		t.Helper()
		op := map[string]any{"type": action, "cwd": repo}
		if commit != "" {
			op["sha"] = commit
		}
		raw, _ := json.Marshal(map[string]any{"type": "workspace", "operation": op})
		req := transport.Request{Command: raw}
		if _, err := b.Handle(t.Context(), req, "agent"); err == nil {
			t.Fatal("agent review allowed")
		}
		data, err := b.Handle(t.Context(), req, "")
		if err != nil {
			t.Fatal(action, err)
		}
		var result struct {
			Payload struct{ Result struct{ Queue reviewQueue } }
		}
		if err := json.Unmarshal(data, &result); err != nil {
			t.Fatal(err)
		}
		return result.Payload.Result.Queue
	}
	q := call("reviewQueue", "")
	if len(q.Entries) != 4 || q.Frontier == nil || *q.Frontier != sha[0] || !q.Entries[2].Needs || !reflect.DeepEqual(q.Entries[1].Plans, []string{"first", "second"}) {
		t.Fatalf("initial %+v", q)
	}
	q = call("reviewApprove", sha[1])
	if q.Frontier == nil || *q.Frontier != sha[1] || len(q.Entries[1].Reviews) != 1 || q.Entries[1].Reviews[0].Reviewer != "Fixture <review@example.invalid>" {
		t.Fatalf("approved %+v", q)
	}
	if err := os.WriteFile(filepath.Join(repo, "plain"), []byte("user edits"), 0600); err != nil {
		t.Fatal(err)
	}
	q = call("reviewReject", sha[2])
	if len(q.Entries) != 5 || !q.Entries[2].Rejected || !q.Entries[2].Reverted || q.Frontier == nil || *q.Frontier != sha[3] || !q.Entries[4].Needs || q.Entries[4].Approved {
		t.Fatalf("rejection %+v", q)
	}
	if data, err := os.ReadFile(filepath.Join(repo, "plain")); err != nil || string(data) != "user edits" || worktreeTestGit(t, repo, "rev-parse", "HEAD") != sha[3] {
		t.Fatal("review changed checkout")
	}
	call("reviewApprove", q.Entries[4].Commit.SHA)
	q = call("reviewPromote", "")
	if len(q.Entries) != 0 || worktreeTestGit(t, origin, "rev-parse", "main") != worktreeTestGit(t, origin, "rev-parse", "dev") || !reflect.DeepEqual(changed, []bool{true, true, true, false}) {
		t.Fatal("promotion failed", q, changed)
	}
}

func TestWorkspaceReviewQueueMatchesRust(t *testing.T) {
	repo, _, sha := reviewFixture(t)
	g, r := worktreeOracleClients(t)
	op := map[string]any{"type": "reviewQueue", "cwd": repo}
	for i := 0; i < 2; i++ {
		if i == 1 {
			worktreeTestGit(t, repo, "notes", "--ref", "qa", "add", "-m", `{"v":1,"reviewer":"a","decision":"rejected","at":9}
{"v":1,"reviewer":"a","decision":"approved","at":10}`, sha[1])
			worktreeTestGit(t, repo, "push", "origin", reviewNotes)
		}
		want := worktreeRequest(t, r, 840+i, op)
		got := worktreeRequest(t, g, 840+i, op)
		if want["status"] != "ok" || !reflect.DeepEqual(want, got) {
			t.Fatalf("review mismatch: Rust %+v Go %+v", want, got)
		}
	}
}
