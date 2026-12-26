package backend

import (
	"os"
	"path/filepath"
	"reflect"
	"testing"
	"time"

	"github.com/gorilla/websocket"
)

func TestWorkspaceRebaseAndAbortMatchRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", "/dev/null")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	t.Setenv("GIT_AUTHOR_DATE", "2001-01-01T00:00:00Z")
	t.Setenv("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z")
	goClient, rustClient := worktreeOracleClients(t)
	prepare := func() string {
		parent := t.TempDir()
		repo := setupWorktreeRepo(t, parent)
		base := filepath.Join(parent, "base")
		worktreeTestGit(t, repo, "worktree", "add", base, "main")
		conflict := filepath.Join(base, "packages", "app", "file.txt")
		if err := os.WriteFile(conflict, []byte("conflicting base\n"), 0600); err != nil {
			t.Fatal(err)
		}
		worktreeTestGit(t, base, "commit", "-am", "conflicting base")
		worktreeTestGit(t, base, "checkout", "-b", "clean-base", "HEAD^")
		if err := os.WriteFile(filepath.Join(base, "independent.txt"), []byte("clean base edit\n"), 0600); err != nil {
			t.Fatal(err)
		}
		worktreeTestGit(t, base, "add", "independent.txt")
		worktreeTestGit(t, base, "commit", "-m", "clean base change")
		return repo
	}
	goPath, rustPath := prepare(), prepare()
	id := 901
	check := func(action string, fields map[string]any) {
		t.Helper()
		id++
		fields["type"], fields["cwd"] = action, rustPath
		rustResult := worktreeRequest(t, rustClient, id, fields)
		fields["cwd"] = goPath
		goResult := worktreeRequest(t, goClient, id, fields)
		if rustResult["status"] != "ok" || !reflect.DeepEqual(rustResult, goResult) {
			t.Fatalf("%s Rust = %v, Go = %v", action, rustResult, goResult)
		}
	}
	original := worktreeTestGit(t, goPath, "rev-parse", "HEAD")
	check("rebaseOnto", map[string]any{"base": "main", "strategy": "rebase"})
	check("rebaseOnto", map[string]any{"base": "main", "strategy": "rebase"})
	if conflicts := worktreeTestGit(t, goPath, "diff", "--name-only", "--diff-filter=U"); conflicts != "packages/app/file.txt" {
		t.Fatal("Go rebase did not leave the Git conflict available")
	}
	check("abortSync", map[string]any{})
	check("abortSync", map[string]any{})
	if head := worktreeTestGit(t, goPath, "rev-parse", "HEAD"); head != original {
		t.Fatal("abort did not restore the original feature checkout")
	}
	check("rebaseOnto", map[string]any{"base": "main", "strategy": "merge"})
	if conflicts := worktreeTestGit(t, goPath, "diff", "--name-only", "--diff-filter=U"); conflicts != "packages/app/file.txt" {
		t.Fatal("Go merge did not leave the Git conflict available")
	}
	check("abortSync", map[string]any{})

	check("rebaseOnto", map[string]any{"base": "clean-base", "onto": "missing-old-base", "strategy": "rebase"})
	worktreeTestGit(t, goPath, "merge-base", "--is-ancestor", "clean-base", "HEAD")
	if got, want := worktreeTestGit(t, goPath, "rev-parse", "HEAD"), worktreeTestGit(t, rustPath, "rev-parse", "HEAD"); got != want {
		t.Fatal("Go produced a different rewritten commit")
	}
}

func TestWorkspaceLandMatchesRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", "/dev/null")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	t.Setenv("GIT_AUTHOR_DATE", "2001-01-01T00:00:00Z")
	t.Setenv("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z")
	goClient, rustClient := worktreeOracleClients(t)
	id := 950
	check := func(goPath, rustPath string, expected string) {
		t.Helper()
		id++
		op := map[string]any{"type": "land", "cwd": rustPath, "base": "main", "strategy": "rebase"}
		rust := worktreeRequest(t, rustClient, id, op)
		op["cwd"] = goPath
		goResult := worktreeRequest(t, goClient, id, op)
		if rust["status"] != "ok" || !reflect.DeepEqual(rust, goResult) {
			t.Fatalf("Rust landing = %v, Go landing = %v", rust, goResult)
		}
		outcome := goResult["payload"].(map[string]any)["result"].(map[string]any)["outcome"].(map[string]any)
		if _, ok := outcome[expected]; !ok {
			t.Fatalf("landing did not report %s: %v", expected, outcome)
		}
	}
	runQueued := func(client *websocket.Conn) map[string]any {
		t.Helper()
		const jobID = "95000000-0000-4000-8000-000000000001"
		repo := setupWorktreeRepo(t, t.TempDir())
		request := func(op map[string]any) map[string]any {
			t.Helper()
			id++
			result := worktreeRequest(t, client, id, op)
			if result["status"] != "ok" {
				t.Fatalf("landing queue operation failed: %v", result)
			}
			return result["payload"].(map[string]any)["result"].(map[string]any)
		}
		start := request(map[string]any{"type": "startLanding", "id": jobID, "cwd": repo, "strategy": "rebase"})
		queued := start["job"].(map[string]any)
		snapshot := request(map[string]any{"type": "landingSnapshot", "queue_id": queued["queueId"]})["snapshot"].(map[string]any)
		jobs := snapshot["jobs"].([]any)
		if len(jobs) != 1 || jobs[0].(map[string]any)["id"] != jobID || jobs[0].(map[string]any)["result"] != nil {
			t.Fatalf("unexpected landing queue snapshot: %v", snapshot)
		}
		deadline := time.Now().Add(5 * time.Second)
		for time.Now().Before(deadline) {
			job := request(map[string]any{"type": "landingJob", "id": jobID})["job"].(map[string]any)
			if job["state"] == "finished" {
				if job["base"] != "main" {
					t.Fatalf("landing did not expose the resolved base: %v", job)
				}
				return job["result"].(map[string]any)
			}
			time.Sleep(10 * time.Millisecond)
		}
		t.Fatal("queued landing did not finish")
		return nil
	}
	if got, want := runQueued(goClient), runQueued(rustClient); !reflect.DeepEqual(got, want) {
		t.Fatalf("queued Go landing = %v, Rust landing = %v", got, want)
	}

	for _, checkedOut := range []bool{false, true} {
		goPath := setupWorktreeRepo(t, t.TempDir())
		rustPath := setupWorktreeRepo(t, t.TempDir())
		base := filepath.Join(t.TempDir(), "base")
		if checkedOut {
			worktreeTestGit(t, goPath, "worktree", "add", base, "main")
			worktreeTestGit(t, rustPath, "worktree", "add", filepath.Join(t.TempDir(), "base"), "main")
		}
		check(goPath, rustPath, "landed")
		if got, head := worktreeTestGit(t, goPath, "rev-parse", "main"), worktreeTestGit(t, goPath, "rev-parse", "HEAD"); got != head {
			t.Fatal("landing did not advance the base ref")
		}
		if checkedOut {
			read, err := os.ReadFile(filepath.Join(base, "packages", "app", "file.txt"))
			if err != nil || string(read) != "feature\n" {
				t.Fatal("landing did not update the base checkout")
			}
		}
		check(goPath, rustPath, "alreadyLanded")
	}
	prepareConflict := func() string {
		repo := setupWorktreeRepo(t, t.TempDir())
		base := filepath.Join(t.TempDir(), "base")
		worktreeTestGit(t, repo, "worktree", "add", base, "main")
		if err := os.WriteFile(filepath.Join(base, "packages", "app", "file.txt"), []byte("conflicting base\n"), 0600); err != nil {
			t.Fatal(err)
		}
		worktreeTestGit(t, base, "commit", "-am", "diverged base")
		return repo
	}
	goPath, rustPath := prepareConflict(), prepareConflict()
	before := worktreeTestGit(t, goPath, "rev-parse", "main")
	check(goPath, rustPath, "conflict")
	if after := worktreeTestGit(t, goPath, "rev-parse", "main"); after != before {
		t.Fatal("a conflicted landing changed the base ref")
	}
}
