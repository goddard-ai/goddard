package backend

import (
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestWorkspaceRepositoryMutationMatchesRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	goClient, rustClient := worktreeOracleClients(t)
	var results [2][]any
	for i := 0; i < 2; i++ {
		client := goClient
		if i == 1 {
			client = rustClient
		}
		root := t.TempDir()
		repo := setupWorktreeRepo(t, root)
		call := func(kind string, fields map[string]any) {
			t.Helper()
			fields["type"] = kind
			fields["cwd"] = repo
			got := worktreeRequest(t, client, 720+len(results[i]), fields)
			if got["status"] != "ok" {
				t.Fatal(kind, got)
			}
			if kind == "deleteBranches" {
				failures := got["payload"].(map[string]any)["result"].(map[string]any)["failures"].([]any)
				if len(failures) != 2 {
					t.Fatal("expected two refusals", failures)
				}
				for _, f := range failures {
					item := f.(map[string]any)
					item["error"] = strings.ReplaceAll(item["error"].(string), canonicalBranchPath(repo), "<checkout>")
				}
			}
			results[i] = append(results[i], got["payload"])
		}
		origin := filepath.Join(root, "remote.git")
		worktreeTestGit(t, root, "init", "--bare", "-b", "main", origin)
		worktreeTestGit(t, repo, "remote", "add", "origin", origin)
		worktreeTestGit(t, repo, "push", "origin", "main")
		worktreeTestGit(t, repo, "update-ref", "-d", "refs/remotes/origin/main")
		call("fetchRemote", map[string]any{"remote": "origin"})
		worktreeTestGit(t, repo, "rev-parse", "--verify", "origin/main")
		worktreeTestGit(t, repo, "branch", "merged")
		call("deleteBranches", map[string]any{"names": []string{"merged", "missing", "feature"}})
		if got := worktreeTestGit(t, repo, "branch", "--list", "merged"); got != "" {
			t.Fatal("merged branch survived")
		}
		path := filepath.Join(root, "linked")
		moved := filepath.Join(root, "moved")
		worktreeTestGit(t, repo, "worktree", "add", "--detach", path, "main")
		if err := os.Rename(path, moved); err != nil {
			t.Fatal(err)
		}
		call("repairWorktrees", map[string]any{"paths": []string{moved, repo}})
		if !strings.Contains(worktreeTestGit(t, repo, "worktree", "list", "--porcelain"), "moved") {
			t.Fatal("worktree was not repaired")
		}
		if err := os.RemoveAll(moved); err != nil {
			t.Fatal(err)
		}
		call("pruneWorktrees", map[string]any{})
		if strings.Contains(worktreeTestGit(t, repo, "worktree", "list", "--porcelain"), "moved") {
			t.Fatal("stale registration survived")
		}
		write := func(name string) {
			t.Helper()
			if err := os.WriteFile(filepath.Join(repo, name), []byte("change"), 0600); err != nil {
				t.Fatal(err)
			}
		}
		tracked := "packages/app/file.txt"
		before := worktreeTestGit(t, repo, "show", "HEAD:"+tracked)
		for _, name := range []string{tracked, "untracked", "staged"} {
			write(name)
			if name != "untracked" {
				worktreeTestGit(t, repo, "add", name)
			}
			call("inspectCommit", map[string]any{})
			call("discardFile", map[string]any{"path": name})
			if name == tracked {
				if data, err := os.ReadFile(filepath.Join(repo, name)); err != nil || strings.TrimSpace(string(data)) != before {
					t.Fatal("not restored")
				}
			} else if _, err := os.Stat(filepath.Join(repo, name)); !os.IsNotExist(err) {
				t.Fatal("not discarded")
			}
		}
		write(".gitignore")
		for range 2 {
			call("ignoreFile", map[string]any{"path": "generated/"})
		}
		if data, err := os.ReadFile(filepath.Join(repo, ".gitignore")); err != nil || string(data) != "change\ngenerated/\n" {
			t.Fatal("ignore mismatch", string(data))
		}
	}
	if !reflect.DeepEqual(results[0], results[1]) {
		t.Fatalf("Go %+v Rust %+v", results[0], results[1])
	}
}

func TestWorkspaceDiscardLiteral(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	repo := setupWorktreeRepo(t, t.TempDir())
	b := &WorkspaceFileBackend{}
	for _, name := range []string{"a.tmp", "b.tmp"} {
		if err := os.WriteFile(filepath.Join(repo, name), []byte("preserve"), 0600); err != nil {
			t.Fatal(err)
		}
	}
	for _, path := range []string{"*.tmp", ".", "../repo"} {
		cmd, _ := json.Marshal(map[string]any{"type": "workspace", "operation": map[string]any{"type": "discardFile", "cwd": repo, "path": path}})
		_, _ = b.Handle(t.Context(), transport.Request{Command: cmd}, "")
	}
	for _, name := range []string{"a.tmp", "b.tmp"} {
		if _, err := os.Stat(filepath.Join(repo, name)); err != nil {
			t.Fatal(err)
		}
	}
}
