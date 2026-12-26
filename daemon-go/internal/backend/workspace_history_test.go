package backend

import (
	"fmt"
	"reflect"
	"testing"
)

func TestWorkspaceHistoryMatchesRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", "/dev/null")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	goClient, rustClient := worktreeOracleClients(t)
	repo := setupWorktreeRepo(t, t.TempDir())
	worktreeTestGit(t, repo, "remote", "add", "origin", t.TempDir())
	worktreeTestGit(t, repo, "switch", "main")
	worktreeTestGit(t, repo, "commit", "--allow-empty", "-m", "Incoming change", "-m", "SEARCH in body")
	worktreeTestGit(t, repo, "update-ref", "refs/remotes/origin/main", "HEAD")
	worktreeTestGit(t, repo, "symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main")
	worktreeTestGit(t, repo, "switch", "feature")
	worktreeTestGit(t, repo, "branch", "--set-upstream-to=origin/main")
	for n := 0; n < 51; n++ {
		worktreeTestGit(t, repo, "commit", "--allow-empty", "-m", fmt.Sprintf("Page match %d", n))
	}
	head := worktreeTestGit(t, repo, "rev-parse", "HEAD")
	id := 530
	check := func(op map[string]any) map[string]any {
		t.Helper()
		id++
		want := worktreeRequest(t, rustClient, id, op)
		got := worktreeRequest(t, goClient, id, op)
		if want["status"] != "ok" || !reflect.DeepEqual(got, want) {
			t.Fatalf("%v: Rust %+v, Go %+v", op, want, got)
		}
		return got["payload"].(map[string]any)["result"].(map[string]any)
	}
	list := func(kind string, skip, limit int) []any {
		t.Helper()
		return check(map[string]any{"type": kind, "cwd": repo, "skip": skip, "limit": limit})["entries"].([]any)
	}
	if got := list("listCommits", 51, 1); len(got) != 1 || got[0].(map[string]any)["additions"] != float64(1) {
		t.Fatalf("paged history = %+v", got)
	}
	if got := list("listBaseCommits", 0, 1); len(got) != 1 || got[0].(map[string]any)["subject"] != "Incoming change" {
		t.Fatalf("default base history = %+v", got)
	}
	if got := list("listUpstreamCommits", 0, 10); len(got) != 1 || got[0].(map[string]any)["body"] != "SEARCH in body" {
		t.Fatalf("incoming history = %+v", got)
	}
	entry := check(map[string]any{"type": "commitEntry", "cwd": repo, "sha": head[:12]})["entry"].(map[string]any)
	if entry["sha"] != head {
		t.Fatalf("abbreviated revision resolved to %+v", entry)
	}
	search := func(kind, query string, offset int) map[string]any {
		t.Helper()
		return check(map[string]any{"type": "searchCommits", "cwd": repo, "scope": map[string]string{"type": kind}, "query": query, "offset": offset})
	}
	first := search("head", " PAGE MATCH ", 0)
	if len(first["entries"].([]any)) != 50 || first["next_offset"] != float64(50) {
		t.Fatalf("first search page has %d entries, cursor %v", len(first["entries"].([]any)), first["next_offset"])
	}
	last := search("head", "page match", 50)
	if len(last["entries"].([]any)) != 1 || last["next_offset"] != nil {
		t.Fatalf("last search page = %+v", last)
	}
	if got := search("allRefs", "search in body", 0)["entries"].([]any); len(got) != 1 {
		t.Fatalf("all-refs body search = %+v", got)
	}
	if got := search("base", "incoming", 0)["entries"].([]any); len(got) != 1 {
		t.Fatalf("base search = %+v", got)
	}
	unborn := t.TempDir()
	worktreeTestGit(t, unborn, "init", "--quiet", "-b", "main")
	if got := check(map[string]any{"type": "listCommits", "cwd": unborn, "skip": 0, "limit": 10})["entries"].([]any); len(got) != 0 {
		t.Fatalf("unborn history = %+v", got)
	}
}
