package backend

import (
	"os"
	"path/filepath"
	"reflect"
	"testing"
)

func TestWorkspaceCheckoutMatchesRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", "/dev/null")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	goClient, rustClient := worktreeOracleClients(t)
	repo := setupWorktreeRepo(t, t.TempDir())
	const path = "packages/app/file.txt"
	id := 300
	check := func(op map[string]any, want map[string]any) {
		t.Helper()
		id++
		expected := worktreeRequest(t, rustClient, id, op)
		actual := worktreeRequest(t, goClient, id, op)
		envelope := map[string]any{"status": "ok", "payload": map[string]any{"type": "workspace", "result": want}}
		if !reflect.DeepEqual(actual, expected) || !reflect.DeepEqual(actual, envelope) {
			t.Fatalf("%v: Go %+v, Rust %+v, expected %+v", op, actual, expected, envelope)
		}
	}
	status := func(cwd string, dirty bool, count float64) {
		t.Helper()
		check(map[string]any{"type": "inspectCheckoutStatus", "cwd": cwd, "base": "main"},
			map[string]any{"type": "checkoutStatus", "status": map[string]any{"uncommitted_changes": dirty, "unpushed_commits": count}})
	}
	status(repo, false, 0)
	worktreeTestGit(t, repo, "remote", "add", "origin", filepath.Join(t.TempDir(), "offline.git"))
	worktreeTestGit(t, repo, "update-ref", "refs/remotes/origin/main", "main")
	status(repo, false, 1)
	check(map[string]any{"type": "inspectCheckoutStatus", "cwd": t.TempDir()}, map[string]any{"type": "checkoutStatus", "status": nil})
	check(map[string]any{"type": "readFileAtRef", "cwd": repo, "path": path, "git_ref": "main"},
		map[string]any{"type": "textFile", "content": "main\n"})

	// A rebased copy on the base contains the same patch at a different SHA.
	worktreeTestGit(t, repo, "switch", "main")
	worktreeTestGit(t, repo, "commit", "--allow-empty", "-m", "base advanced")
	worktreeTestGit(t, repo, "cherry-pick", "feature")
	worktreeTestGit(t, repo, "switch", "feature")
	status(repo, false, 0)
	if err := os.WriteFile(filepath.Join(repo, path), []byte("dirty\n"), 0600); err != nil {
		t.Fatal(err)
	}
	status(repo, true, 0)

	for _, client := range []struct {
		name string
		run  func(int, map[string]any) map[string]any
	}{
		{"Rust", func(id int, op map[string]any) map[string]any { return worktreeRequest(t, rustClient, id, op) }},
		{"Go", func(id int, op map[string]any) map[string]any { return worktreeRequest(t, goClient, id, op) }},
	} {
		t.Run(client.name, func(t *testing.T) {
			mutate := func(action, cwd, path string) {
				t.Helper()
				id++
				outcome := client.run(id, map[string]any{"type": action, "cwd": cwd, "path": path})
				want := map[string]any{"status": "ok", "payload": map[string]any{"type": "workspace", "result": map[string]any{"type": "ack"}}}
				if !reflect.DeepEqual(outcome, want) {
					t.Fatalf("%s outcome = %+v", action, outcome)
				}
			}
			mutate("stageFile", repo, path)
			if got := worktreeTestGit(t, repo, "diff", "--cached", "--name-only"); got != path {
				t.Fatalf("index entry = %q, want %q", got, path)
			}
			mutate("unstageFile", repo, path)
			if got := worktreeTestGit(t, repo, "diff", "--name-only"); got != path {
				t.Fatalf("working copy edit = %q, want %q", got, path)
			}

			unborn := t.TempDir()
			worktreeTestGit(t, unborn, "init", "--quiet", "-b", "main")
			if err := os.WriteFile(filepath.Join(unborn, "new.txt"), []byte("new\n"), 0600); err != nil {
				t.Fatal(err)
			}
			mutate("stageFile", unborn, "new.txt")
			mutate("unstageFile", unborn, "new.txt")
			if got := worktreeTestGit(t, unborn, "status", "--porcelain"); got != "?? new.txt" {
				t.Fatalf("unborn working copy = %q", got)
			}
		})
	}
}

func TestWorkspaceRemoteFileMatchesRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	goClient, rustClient := worktreeOracleClients(t)
	repo := setupWorktreeRepo(t, t.TempDir())
	sub := filepath.Join(repo, "packages/app")
	n := 2800
	check := func(path, reference string) {
		t.Helper()
		n++
		op := map[string]any{"type": "resolveRemoteFile", "cwd": sub, "path": path}
		got, want := worktreeRequest(t, goClient, n, op), worktreeRequest(t, rustClient, n, op)
		if !reflect.DeepEqual(got, want) || got["status"] != "ok" {
			t.Fatal(got, want)
		}
		file := got["payload"].(map[string]any)["result"].(map[string]any)["file"]
		if reference == "" {
			if file != nil {
				t.Fatal(file)
			}
			return
		}
		if !reflect.DeepEqual(file, map[string]any{"path": "packages/app/" + path, "reference": reference}) {
			t.Fatal(file)
		}
	}
	git := func(args ...string) string { return worktreeTestGit(t, repo, args...) }
	check("file.txt", "")
	git("remote", "add", "origin", filepath.Join(repo, "unused"))
	git("update-ref", "refs/remotes/origin/feature", "HEAD")
	check("file.txt", "feature")
	check("*.txt", "")
	git("update-ref", "refs/remotes/origin/shared", "HEAD")
	git("branch", "--set-upstream-to=origin/shared", "feature")
	check("file.txt", "shared")
	if err := os.WriteFile(filepath.Join(sub, "new.txt"), []byte("test"), 0600); err != nil {
		t.Fatal(err)
	}
	git("add", "packages/app/new.txt")
	check("new.txt", "")
	git("commit", "-m", "not on origin")
	git("switch", "--detach", "HEAD")
	check("file.txt", "")
	git("switch", "--detach", "HEAD^")
	check("file.txt", git("rev-parse", "HEAD"))
}
