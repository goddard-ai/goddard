package backend

import (
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/gorilla/websocket"
)

func TestWorkspaceSnapshotRefsMatchRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", "/dev/null")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	t.Setenv("GIT_AUTHOR_DATE", "2001-01-01T00:00:00Z")
	t.Setenv("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z")
	goClient, rustClient := worktreeOracleClients(t)
	goRepo := setupWorktreeRepo(t, t.TempDir())
	rustRepo := setupWorktreeRepo(t, t.TempDir())
	const tracked = "packages/app/file.txt"
	const untracked = "packages/app/draft.txt"
	const baseline = "refs/waku/archive-fixture"
	const safety = "refs/waku/revert-backup-fixture"

	id := 1230
	check := func(kind, ref, subdir string) {
		t.Helper()
		id++
		op := func(client *websocket.Conn, repo string) map[string]any {
			return worktreeRequest(t, client, id, map[string]any{"type": kind, "cwd": filepath.Join(repo, subdir), "git_ref": ref})
		}
		want, got := op(rustClient, rustRepo), op(goClient, goRepo)
		if want["status"] != "ok" || !reflect.DeepEqual(want, got) {
			t.Fatalf("%s %s: Rust %+v, Go %+v", kind, ref, want, got)
		}
	}
	for _, repo := range []string{goRepo, rustRepo} {
		for name, content := range map[string]string{
			tracked: "unsaved change\n", untracked: "new draft\n", "outside.txt": "outside scope\n",
		} {
			if err := os.WriteFile(filepath.Join(repo, name), []byte(content), 0600); err != nil {
				t.Fatal(err)
			}
		}
		worktreeTestGit(t, repo, "add", "--", tracked)
	}
	check("captureCommittedRef", baseline, "")
	check("captureRef", safety, "")
	for _, repo := range []string{goRepo, rustRepo} {
		head := worktreeTestGit(t, repo, "rev-parse", "HEAD")
		if parent := worktreeTestGit(t, repo, "rev-parse", safety+"^1"); parent != head {
			t.Fatalf("safety parent = %q, HEAD = %q", parent, head)
		}
		if tree := worktreeTestGit(t, repo, "rev-parse", baseline+"^{tree}", "HEAD^{tree}"); strings.Split(tree, "\n")[0] != strings.Split(tree, "\n")[1] {
			t.Fatalf("archive tree differs from HEAD: %q", tree)
		}
		if staged := worktreeTestGit(t, repo, "diff", "--cached", "--name-only"); staged != tracked {
			t.Fatalf("snapshot changed the index: %q", staged)
		}
	}

	check("restoreRef", baseline, "packages/app")
	for _, repo := range []string{goRepo, rustRepo} {
		got, err := os.ReadFile(filepath.Join(repo, tracked))
		if err != nil || string(got) != "feature\n" {
			t.Fatalf("restored tracked file: %q %v", got, err)
		}
		if _, err := os.Stat(filepath.Join(repo, untracked)); !os.IsNotExist(err) {
			t.Fatalf("restored scope retained a post-checkpoint file: %v", err)
		}
		if outside, err := os.ReadFile(filepath.Join(repo, "outside.txt")); err != nil || string(outside) != "outside scope\n" {
			t.Fatalf("restore modified out-of-scope file: %q %v", outside, err)
		}
	}
	check("restoreRef", safety, "packages/app")
	for _, repo := range []string{goRepo, rustRepo} {
		for name, want := range map[string]string{tracked: "unsaved change\n", untracked: "new draft\n"} {
			got, err := os.ReadFile(filepath.Join(repo, name))
			if err != nil || string(got) != want {
				t.Fatalf("safety restore of %s: %q %v", name, got, err)
			}
		}
		if staged := worktreeTestGit(t, repo, "diff", "--cached", "--name-only"); staged != "" {
			t.Fatalf("restoration left files in the index: %q", staged)
		}
	}
	check("deleteRef", safety, "")
	check("deleteRef", safety, "")
	if got := worktreeTestGit(t, goRepo, "for-each-ref", "--format=%(refname)", "refs/waku"); got != baseline {
		t.Fatalf("deleting safety ref left %q, want %q", got, baseline)
	}
}
