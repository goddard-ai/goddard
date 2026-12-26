package backend

import (
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/gorilla/websocket"
)

func TestWorkspaceTurnStartMatchesRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", "/dev/null")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	t.Setenv("GIT_AUTHOR_DATE", "2001-01-01T00:00:00Z")
	t.Setenv("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z")
	goClient, rustClient := worktreeOracleClients(t)
	goRepo := setupWorktreeRepo(t, t.TempDir())
	rustRepo := setupWorktreeRepo(t, t.TempDir())
	const session = "70000000-0000-4000-8000-000000000003"
	const path = "packages/app/file.txt"
	prefix := workspaceTurnRefPrefix(session)
	id := 910
	type snapshot struct{ start, baseline, marker, tree, parents, message string }
	capture := func(client *websocket.Conn, repo, edit string) snapshot {
		t.Helper()
		if err := os.WriteFile(filepath.Join(repo, path), []byte(edit), 0600); err != nil {
			t.Fatal(err)
		}
		id++
		result := worktreeRequest(t, client, id, map[string]any{
			"type": "captureTurnStart", "cwd": filepath.Join(repo, "packages/app"), "session_id": session, "turn_count": 1,
		})
		if result["status"] != "ok" {
			t.Fatalf("capture turn start: %+v", result)
		}
		return snapshot{
			start:    worktreeTestGit(t, repo, "rev-parse", prefix+"start-1"),
			baseline: worktreeTestGit(t, repo, "rev-parse", prefix+"0"),
			marker:   worktreeTestGit(t, repo, "rev-parse", prefix+"base-1"),
			tree:     worktreeTestGit(t, repo, "rev-parse", prefix+"start-1^{tree}"),
			parents:  worktreeTestGit(t, repo, "show", "-s", "--format=%P", prefix+"start-1"),
			message:  worktreeTestGit(t, repo, "show", "-s", "--format=%B", prefix+"start-1"),
		}
	}
	check := func(want, got snapshot) {
		t.Helper()
		// Storage compatibility relies on trees, metadata, parents, and ref
		// relationships. It doesn't require identical commit timestamps.
		if want.tree != got.tree || want.parents != got.parents || want.message != got.message ||
			want.marker != got.marker || (want.start == want.baseline) != (got.start == got.baseline) {
			t.Fatalf("Rust snapshot %+v, Go snapshot %+v", want, got)
		}
	}
	initialRust := capture(rustClient, rustRepo, "dirty before turn\n")
	initialGo := capture(goClient, goRepo, "dirty before turn\n")
	check(initialRust, initialGo)
	if initialGo.start != initialGo.baseline || !strings.Contains(initialGo.message, "Waku-Turn-Start:") {
		t.Fatalf("initial start refs and metadata = %+v", initialGo)
	}
	rustRetry := capture(rustClient, rustRepo, "retry with newer edit\n")
	goRetry := capture(goClient, goRepo, "retry with newer edit\n")
	check(rustRetry, goRetry)
	if goRetry.baseline != initialGo.baseline || goRetry.start == initialGo.start {
		t.Fatalf("retry replaced the baseline or kept the old start: %+v", goRetry)
	}
	if got := worktreeTestGit(t, goRepo, "diff", "--cached", "--name-only"); got != "" {
		t.Fatalf("capture changed staged files: %q", got)
	}

	for _, op := range []map[string]any{
		{"type": "sessionTurnRefs", "session_id": session},
		{"type": "hasRef", "git_ref": prefix + "start-1"},
		{"type": "hasRef", "git_ref": prefix + "4"},
	} {
		id++
		op["cwd"] = rustRepo
		want := worktreeRequest(t, rustClient, id, op)
		op["cwd"] = goRepo
		got := worktreeRequest(t, goClient, id, op)
		if want["status"] != "ok" || !reflect.DeepEqual(want, got) {
			t.Fatalf("%v Rust %+v, Go %+v", op["type"], want, got)
		}
	}
	id++
	stale := worktreeRequest(t, goClient, id, map[string]any{
		"type": "captureTurnStart", "cwd": goRepo, "session_id": session, "turn_count": 2, "history_generation": 1,
	})
	if stale["status"] != "error" || worktreeTestGit(t, goRepo, "for-each-ref", "--format=%(refname)", prefix+"*-2") != "" {
		t.Fatalf("obsolete capture wrote refs: %+v", stale)
	}
}
