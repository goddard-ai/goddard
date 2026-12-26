package backend

import (
	"os"
	"path/filepath"
	"reflect"
	"testing"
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
