package backend

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
)

func TestWorkspaceUpstreamMatchesRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	var polls atomic.Int32
	goClient, rustClient := worktreeOracleClientsWithBackend(t, &WorkspaceFileBackend{NoteRepoActivity: func() { polls.Add(1) }})
	var results []string
	for i := 0; i < 2; i++ {
		client := goClient
		if i == 1 {
			client = rustClient
		}
		root := canonicalBranchPath(t.TempDir())
		repo := setupWorktreeRepo(t, root)
		n := 0
		call := func(kind string, ok bool, fields map[string]any) {
			t.Helper()
			fields["type"] = kind
			fields["cwd"] = repo
			got := worktreeRequest(t, client, 810+n, fields)
			if (got["status"] == "ok") != ok {
				t.Fatal(kind, got)
			}
			data, err := json.Marshal(got)
			if err != nil {
				t.Fatal(err)
			}
			normalized := strings.ReplaceAll(string(data), root, "<root>")
			if i == 0 {
				results = append(results, normalized)
			} else if results[n] != normalized {
				t.Errorf("%d %s Go %s Rust %s", n, kind, results[n], normalized)
			}
			n++
		}
		base := func(kind string) { t.Helper(); call(kind, true, map[string]any{"base": "main"}) }
		base("basePushState")
		base("fetchUpstream")
		base("pushBase")
		call("push", false, map[string]any{})
		origin := filepath.Join(root, "remote.git")
		worktreeTestGit(t, root, "init", "--bare", "-b", "main", origin)
		worktreeTestGit(t, repo, "remote", "add", "origin", origin)
		worktreeTestGit(t, repo, "push", "-u", "origin", "main")
		write := func(dir, text string) {
			t.Helper()
			if err := os.WriteFile(filepath.Join(dir, "change"), []byte(text), 0600); err != nil {
				t.Fatal(err)
			}
		}
		write(repo, "one")
		commit := func(include, push, ok bool) {
			t.Helper()
			call("commit", ok, map[string]any{"message": "[thinking] skip\nCommit subject: \"Add change.\"\n[tool] skip", "include_unstaged": include, "push": push})
		}
		commit(false, false, false)
		commit(true, true, true)
		if got := worktreeTestGit(t, origin, "log", "-1", "--format=%s", "feature"); got != "Add change" {
			t.Fatal(got)
		}
		write(repo, "two")
		worktreeTestGit(t, repo, "add", "change")
		write(repo, "three")
		commit(false, false, true)
		if got := worktreeTestGit(t, repo, "show", "HEAD:change"); got != "two" {
			t.Fatal(got)
		}
		call("push", true, map[string]any{})
		commit(true, true, true)
		pull := func(ff, ok bool) {
			t.Helper()
			call("pullUpstream", ok, map[string]any{"strategy": "merge", "fast_forward_only": ff})
		}
		pull(false, true)
		pull(true, false)
		linked := filepath.Join(root, "linked")
		worktreeTestGit(t, repo, "worktree", "add", linked, "main")
		worktreeTestGit(t, repo, "push", "origin", "feature:main")
		base("fetchUpstream")
		base("basePushState")
		call("syncBase", true, map[string]any{"base": "main", "strategy": "rebase"})
		if got := worktreeTestGit(t, linked, "show", "HEAD:change"); got != "three" {
			t.Fatal(got)
		}
		base("pushBase")
		advance := func(text string) {
			write(linked, text)
			worktreeTestGit(t, linked, "commit", "-am", text)
			worktreeTestGit(t, linked, "push", "origin", "main:feature")
		}
		advance("four")
		pull(true, true)
		write(repo, "local")
		commit(true, false, true)
		advance("remote")
		pull(false, true)
		pull(false, true)
		if got := worktreeTestGit(t, repo, "diff", "--name-only", "--diff-filter=U"); got != "change" {
			t.Fatal(got)
		}
		base("pushBase")
		worktreeTestGit(t, linked, "commit", "--allow-empty", "-m", "advance base")
		worktreeTestGit(t, linked, "checkout", "--detach")

		base("pushBase")
		if worktreeTestGit(t, origin, "rev-parse", "main") != worktreeTestGit(t, repo, "rev-parse", "main") {
			t.Fatal("base not pushed")
		}
	}
	if got := polls.Load(); got != 9 {
		t.Errorf("got %d polls", got)
	}
}
