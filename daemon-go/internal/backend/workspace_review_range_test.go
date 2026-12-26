package backend

import (
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
)

func TestWorkspaceReviewRangesMatchRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", "/dev/null")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	goClient, rustClient := worktreeOracleClients(t)
	repo := setupWorktreeRepo(t, t.TempDir())
	id := 750
	compare := func(cwd string, source any) map[string]any {
		t.Helper()
		id++
		request := map[string]any{"type": "collectReviewDiff", "cwd": cwd, "source": source}
		want := worktreeRequest(t, rustClient, id, request)
		got := worktreeRequest(t, goClient, id, request)
		if want["status"] != "ok" || !reflect.DeepEqual(got, want) {
			t.Fatalf("%v: Rust %+v, Go %+v", source, want, got)
		}
		return got["payload"].(map[string]any)["result"].(map[string]any)["data"].(map[string]any)
	}
	write := func(root, path, text string) {
		t.Helper()
		if err := os.WriteFile(filepath.Join(root, path), []byte(text), 0600); err != nil {
			t.Fatal(err)
		}
	}
	const path = "packages/app/file.txt"
	write(repo, path, "feature\nstaged line\n")
	worktreeTestGit(t, repo, "add", "--", path)
	write(repo, path, "feature\nstaged line\nworking line\n")
	write(repo, "packages/app/new.txt", "new in subtree\n")
	write(repo, "external.txt", "new outside subtree\n")
	// This ignore rule lives in Git metadata, so the scope stays unchanged.
	write(repo, ".git/info/exclude", "ignored.txt\n")
	write(repo, "packages/app/ignored.txt", "ignored contents\n")
	before := worktreeTestGit(t, repo, "ls-files", "--stage")
	for _, source := range []string{"uncommitted", "unstaged", "staged", "committed", "branch"} {
		diff := compare(filepath.Join(repo, "packages", "app"), source)
		patch := diff["patch"].(string)
		if strings.Contains(patch, "external.txt") || strings.Contains(patch, "ignored.txt") {
			t.Fatalf("%s leaked paths outside the selected scope: %q", source, patch)
		}
		if source == "staged" && (!strings.Contains(patch, "+staged line") || strings.Contains(patch, "+working line")) {
			t.Fatalf("staged review patch = %q", patch)
		}
		if source == "unstaged" && (!strings.Contains(patch, "+working line") || !strings.Contains(patch, "+new in subtree")) {
			t.Fatalf("unstaged review patch = %q", patch)
		}
	}
	if after := worktreeTestGit(t, repo, "ls-files", "--stage"); before != after {
		t.Fatalf("index entries changed: before %q after %q", before, after)
	}

	const session = "70000000-0000-4000-8000-000000000001"
	const turn = "70000000-0000-4000-8000-000000000002"
	prefix := "refs/waku/session-" + session + "-turn-"
	worktreeTestGit(t, repo, "update-ref", prefix+"0", "main")
	worktreeTestGit(t, repo, "update-ref", prefix+"1", "feature")
	source := map[string]any{"lastTurn": map[string]any{"session_id": session, "turn_id": turn, "turn_count": 1}}
	diff := compare(repo, source)
	if got := diff["numstat"]; got != fmt.Sprintf("1\t1\t%s\n", path) {
		t.Fatalf("legacy checkpoint fallback diff = %v", got)
	}
	worktreeTestGit(t, repo, "update-ref", prefix+"start-1", "main")
	worktreeTestGit(t, repo, "update-ref", prefix+"diff-1", "feature")
	if got := compare(repo, source)["patch"]; got != "" {
		t.Fatalf("diff base did not take precedence: %v", got)
	}

	unborn := t.TempDir()
	worktreeTestGit(t, unborn, "init", "--quiet", "-b", "main")
	write(unborn, "new.txt", "unborn file\n")
	if patch := compare(unborn, "uncommitted")["patch"].(string); !strings.Contains(patch, "+unborn file") {
		t.Fatalf("unborn review patch = %q", patch)
	}
}
