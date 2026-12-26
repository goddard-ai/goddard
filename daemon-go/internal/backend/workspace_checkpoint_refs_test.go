package backend

import (
	"reflect"
	"strings"
	"testing"
)

func TestWorkspaceCheckpointRefMutationsMatchRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", "/dev/null")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	t.Setenv("GIT_AUTHOR_DATE", "2001-01-01T00:00:00Z")
	t.Setenv("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z")
	goClient, rustClient := worktreeOracleClients(t)
	goRepo := setupWorktreeRepo(t, t.TempDir())
	rustRepo := setupWorktreeRepo(t, t.TempDir())
	const source = "70000000-0000-4000-8000-000000000041"
	const target = "70000000-0000-4000-8000-000000000042"
	const unrelated = "70000000-0000-4000-8000-000000000043"
	src, dst := workspaceTurnRefPrefix(source), workspaceTurnRefPrefix(target)
	for _, repo := range []string{goRepo, rustRepo} {
		for _, suffix := range []string{"0", "1", "2", "start-1", "diff-1", "base-1", "start-2", "diff-2", "base-2"} {
			worktreeTestGit(t, repo, "update-ref", src+suffix, "feature")
		}
		worktreeTestGit(t, repo, "update-ref", workspaceTurnRefPrefix(unrelated)+"2", "main")
		worktreeTestGit(t, repo, "update-ref", dst+"1", "main")
		worktreeTestGit(t, repo, "update-ref", src+"untouched-9", "main")
	}
	read := func(repo string) string {
		t.Helper()
		return worktreeTestGit(t, repo, "for-each-ref", "--format=%(refname) %(objectname)", "refs/waku")
	}
	id := 1100
	check := func(op map[string]any) string {
		t.Helper()
		id++
		op["cwd"] = rustRepo
		want := worktreeRequest(t, rustClient, id, op)
		op["cwd"] = goRepo
		got := worktreeRequest(t, goClient, id, op)
		if want["status"] != "ok" || !reflect.DeepEqual(want, got) {
			t.Fatalf("%v: Rust %+v, Go %+v", op, want, got)
		}
		expected, actual := read(rustRepo), read(goRepo)
		if expected != actual {
			t.Fatalf("%v: Rust refs %q, Go refs %q", op["type"], expected, actual)
		}
		return actual
	}
	copied := check(map[string]any{"type": "copySessionRefs", "source_session_id": source, "target_session_id": target, "through_turn_count": 1})
	for _, suffix := range []string{"0 ", "1 ", "start-1 ", "diff-1 ", "base-1 "} {
		if !strings.Contains(copied, dst+suffix) {
			t.Fatalf("copy omitted %q: %s", suffix, copied)
		}
	}
	if strings.Contains(copied, dst+"2 ") || strings.Contains(copied, dst+"start-2 ") {
		t.Fatalf("copy exceeded the selected turn: %s", copied)
	}
	trimmed := check(map[string]any{"type": "deleteTurnRefsAfter", "session_id": source, "retained_turn_count": 1, "previous_turn_count": 2})
	for _, suffix := range []string{"2 ", "start-2 ", "diff-2 ", "base-2 "} {
		if strings.Contains(trimmed, src+suffix) {
			t.Fatalf("rewind kept %q: %s", suffix, trimmed)
		}
	}
	remainder := check(map[string]any{"type": "deleteSessionRefs", "session_id": source})
	if strings.Contains(remainder, src+"1 ") || !strings.Contains(remainder, src+"untouched-9 ") ||
		!strings.Contains(remainder, dst+"1 ") || !strings.Contains(remainder, workspaceTurnRefPrefix(unrelated)+"2 ") {
		t.Fatalf("session deletion affected the wrong refs: %s", remainder)
	}
	check(map[string]any{"type": "deleteSessionRefs", "session_id": source})
}
