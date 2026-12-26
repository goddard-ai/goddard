package backend

import (
	"os"
	"path/filepath"
	"reflect"
	"testing"
)

func TestWorkspaceGitPanelMatchesRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", "/dev/null")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	goClient, rustClient := worktreeOracleClients(t)
	repo := setupWorktreeRepo(t, t.TempDir())
	origin := filepath.Join(t.TempDir(), "offline.git")
	worktreeTestGit(t, repo, "remote", "add", "origin", origin)
	worktreeTestGit(t, repo, "update-ref", "refs/remotes/origin/main", "main")
	worktreeTestGit(t, repo, "branch", "--set-upstream-to=origin/main")
	const path = "packages/app/file.txt"
	write := func(name, content string) {
		t.Helper()
		if err := os.WriteFile(filepath.Join(repo, name), []byte(content), 0600); err != nil {
			t.Fatal(err)
		}
	}
	id := 410
	check := func(cwd string) map[string]any {
		t.Helper()
		id++
		op := map[string]any{"type": "inspectGitPanel", "cwd": cwd, "base": "main"}
		rust := worktreeRequest(t, rustClient, id, op)
		goResult := worktreeRequest(t, goClient, id, op)
		if rust["status"] != "ok" || !reflect.DeepEqual(goResult, rust) {
			t.Fatalf("Git panel Rust %+v, Go %+v", rust, goResult)
		}
		return goResult["payload"].(map[string]any)["result"].(map[string]any)
	}

	write(path, "feature\nworking edit\n")
	snapshot := check(repo)["snapshot"].(map[string]any)
	if len(snapshot["unstaged"].([]any)) != 1 {
		t.Fatalf("unstaged-only snapshot = %+v", snapshot)
	}
	worktreeTestGit(t, repo, "add", "--", path)
	write(path, "feature\nworking edit\nlater edit\n")
	write("untracked\tfile.txt", "untracked\n")
	snapshot = check(repo)["snapshot"].(map[string]any)
	if len(snapshot["staged"].([]any)) != 1 || len(snapshot["unstaged"].([]any)) != 2 || snapshot["land_target"] == nil {
		t.Fatalf("partially staged snapshot = %+v", snapshot)
	}

	worktreeTestGit(t, repo, "commit", "-m", "staged work")
	worktreeTestGit(t, repo, "restore", "--", path)
	worktreeTestGit(t, repo, "mv", path, "packages/app/renamed.txt")
	write("packages/app/renamed.txt", "feature\nworking edit\nrename edit\n")
	worktreeTestGit(t, repo, "add", "--", "packages/app/renamed.txt")
	worktreeTestGit(t, repo, "switch", "--detach")
	snapshot = check(filepath.Join(repo, "packages", "app"))["snapshot"].(map[string]any)
	rename := snapshot["staged"].([]any)[0].(map[string]any)
	if rename["status"] != "R" || rename["path"] != "packages/app/renamed.txt" || rename["additions"] != float64(1) || snapshot["upstream"] != nil {
		t.Fatalf("detached rename snapshot = %+v", snapshot)
	}
	if missing := check(t.TempDir())["snapshot"]; missing != nil {
		t.Fatalf("outside repository snapshot = %+v", missing)
	}
}
