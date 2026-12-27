package backend

import (
	"bufio"
	"context"
	"encoding/json"
	"fmt"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/gorilla/websocket"
)

func worktreeOracleClients(t *testing.T) (*websocket.Conn, *websocket.Conn) {
	t.Helper()
	return worktreeOracleClientsWithBackend(t, &WorkspaceFileBackend{})
}

func worktreeOracleClientsWithBackend(t *testing.T, backend transport.RequestBackend) (*websocket.Conn, *websocket.Conn) {
	t.Helper()
	return worktreeOracleClientsIn(t, backend, t.TempDir())
}

func worktreeOracleClientsIn(t *testing.T, backend transport.RequestBackend, daemonRoot string) (*websocket.Conn, *websocket.Conn) {
	t.Helper()
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon")
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	if workspace, ok := backend.(*WorkspaceFileBackend); ok {
		closeQueue, err := workspace.StartLandingQueue(t.Context(), hub)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(closeQueue)
	}

	dispatcher := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: backend}
	connection := &transport.ExperimentalConnection{Dispatcher: dispatcher, Runtime: transport.NewRuntimeQueues(dispatcher)}
	server := httptest.NewServer(&transport.Server{ProtocolVersion: 21, PrimaryToken: "fixture-token", Pair: func(context.Context, string) transport.PairDecision { return transport.PairDecision{} }, Handle: connection.Handle})
	t.Cleanup(server.Close)
	goClient := openFixtureClient(t, strings.TrimPrefix(server.URL, "http://"))
	t.Cleanup(func() { _ = goClient.Close() })

	cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
	cmd.Env = append(os.Environ(), "HOME="+daemonRoot, "GODDARD_DATA_DIR="+daemonRoot, "GODDARD_DEV_DATA_DIR="+daemonRoot, "GODDARD_DAEMON_TOKEN=fixture-token")
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = cmd.Process.Kill(); _ = cmd.Wait() })
	ready := make(chan string, 1)
	go func() {
		var v struct {
			Address string `json:"address"`
		}
		if json.NewDecoder(bufio.NewReader(stdout)).Decode(&v) != nil {
			ready <- ""
			return
		}
		ready <- v.Address
	}()
	var address string
	select {
	case address = <-ready:
		if address == "" {
			t.Fatal("Rust daemon did not start")
		}
	case <-time.After(15 * time.Second):
		t.Fatal("Rust daemon timed out")
	}
	rustClient := openFixtureClient(t, address)
	t.Cleanup(func() { _ = rustClient.Close() })
	_ = goClient.SetReadDeadline(time.Now().Add(30 * time.Second))
	_ = rustClient.SetReadDeadline(time.Now().Add(30 * time.Second))
	return goClient, rustClient
}
func worktreeTestGit(t *testing.T, cwd string, args ...string) string {
	t.Helper()
	cmd := exec.Command("git", args...)
	cmd.Dir = cwd
	out, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("git %v: %s %v", args, out, err)
	}
	return strings.TrimSpace(string(out))
}
func worktreeRequest(t *testing.T, client *websocket.Conn, id int, op map[string]any) map[string]any {
	t.Helper()
	requestID := fmt.Sprintf("00000000-0000-4000-8000-%012d", id)
	if err := client.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "workspace", "operation": op}}); err != nil {
		t.Fatal(err)
	}
	for {
		var msg map[string]any
		if err := client.ReadJSON(&msg); err != nil {
			t.Fatal(err)
		}
		if msg["type"] == "response" && msg["requestId"] == requestID {
			return msg["outcome"].(map[string]any)
		}
	}
}
func setupWorktreeRepo(t *testing.T, parent string) string {
	t.Helper()
	repo := filepath.Join(parent, "repo")
	if err := os.Mkdir(repo, 0700); err != nil {
		t.Fatal(err)
	}
	worktreeTestGit(t, repo, "init", "--quiet", "-b", "main")
	worktreeTestGit(t, repo, "config", "user.name", "Fixture")
	worktreeTestGit(t, repo, "config", "user.email", "fixture@example.invalid")
	worktreeTestGit(t, repo, "config", "commit.gpgsign", "false")
	if err := os.MkdirAll(filepath.Join(repo, "packages", "app"), 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(repo, "packages", "app", "file.txt"), []byte("main\n"), 0600); err != nil {
		t.Fatal(err)
	}
	worktreeTestGit(t, repo, "add", ".")
	worktreeTestGit(t, repo, "commit", "--quiet", "-m", "base")
	worktreeTestGit(t, repo, "checkout", "--quiet", "-b", "feature")
	if err := os.WriteFile(filepath.Join(repo, "packages", "app", "file.txt"), []byte("feature\n"), 0600); err != nil {
		t.Fatal(err)
	}
	worktreeTestGit(t, repo, "add", ".")
	worktreeTestGit(t, repo, "commit", "--quiet", "-m", "feature")
	return repo
}
func TestCreateWorktreeMatchesRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", "/dev/null")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	t.Setenv("GIT_AUTHOR_DATE", "2001-01-01T00:00:00Z")
	t.Setenv("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z")
	goClient, rustClient := worktreeOracleClients(t)
	goParent, rustParent := t.TempDir(), t.TempDir()
	goRepo, rustRepo := setupWorktreeRepo(t, goParent), setupWorktreeRepo(t, rustParent)
	create := func(client *websocket.Conn, repo string, id int, name, base any) map[string]any {
		op := map[string]any{"type": "createWorktree", "project_path": filepath.Join(repo, "packages", "app"), "name": name, "base_ref": base, "sync_default_branch": false, "sync_branches": []string{}}
		return worktreeRequest(t, client, id, op)
	}
	expected, actual := create(rustClient, rustRepo, 20, "  named task  ", "main"), create(goClient, goRepo, 20, "  named task  ", "main")
	wantJSON, _ := json.Marshal(expected)
	gotJSON, _ := json.Marshal(actual)
	rustCanonical, _ := filepath.EvalSymlinks(rustParent)
	goCanonical, _ := filepath.EvalSymlinks(goParent)
	if strings.ReplaceAll(string(wantJSON), rustCanonical, "ROOT") != strings.ReplaceAll(string(gotJSON), goCanonical, "ROOT") {
		t.Fatalf("creation Rust %s Go %s", wantJSON, gotJSON)
	}
	for _, outcome := range []map[string]any{expected, actual} {
		worktree := outcome["payload"].(map[string]any)["result"].(map[string]any)["worktree"].(map[string]any)
		data, err := os.ReadFile(filepath.Join(worktree["path"].(string), "file.txt"))
		if err != nil || string(data) != "main\n" {
			t.Fatalf("created content %q %v", data, err)
		}
	}
	for i, tc := range []struct{ name, base any }{{"named task", "main"}, {"unused", "missing-ref"}, {"unused", nil}} {
		if i == 2 { // An invalid explicit name follows Rust's generated-name path.
			tc.name = "../bad"
		}
		expected, actual = create(rustClient, rustRepo, 21+i, tc.name, tc.base), create(goClient, goRepo, 21+i, tc.name, tc.base)
		if i < 2 {
			if expected["status"] != "error" || actual["status"] != "error" {
				t.Fatalf("create rejection Rust %+v Go %+v", expected, actual)
			}
			continue
		}
		for _, outcome := range []map[string]any{expected, actual} {
			if outcome["status"] != "ok" {
				t.Fatalf("generated creation: %+v", outcome)
			}
			w := outcome["payload"].(map[string]any)["result"].(map[string]any)["worktree"].(map[string]any)
			name := w["name"].(string)
			if strings.ContainsAny(name, "/\\") || !strings.Contains(name, "-") {
				t.Fatalf("invalid generated name %q", name)
			}
			data, err := os.ReadFile(filepath.Join(w["path"].(string), "file.txt"))
			if err != nil || string(data) != "feature\n" {
				t.Fatalf("default base content %q %v", data, err)
			}
		}
	}
	// Existing source and created worktrees remain separate on disk.
	a, _ := os.ReadFile(filepath.Join(goRepo, "packages", "app", "file.txt"))
	b, _ := os.ReadFile(filepath.Join(rustRepo, "packages", "app", "file.txt"))
	if !reflect.DeepEqual(a, b) || string(a) != "feature\n" {
		t.Fatalf("source changed %q %q", a, b)
	}
}

func TestCreateWorktreeLFSFallbackMatchesRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", "/dev/null")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	t.Setenv("GIT_AUTHOR_DATE", "2001-01-01T00:00:00Z")
	t.Setenv("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z")
	goClient, rustClient := worktreeOracleClients(t)
	goRepo, rustRepo := setupWorktreeRepo(t, t.TempDir()), setupWorktreeRepo(t, t.TempDir())
	for _, repo := range []string{goRepo, rustRepo} {
		worktreeTestGit(t, repo, "config", "filter.lfs.smudge", "git-lfs-missing-for-test smudge -- %f")
		worktreeTestGit(t, repo, "config", "filter.lfs.clean", "cat")
		worktreeTestGit(t, repo, "config", "filter.lfs.required", "true")
		if err := os.WriteFile(filepath.Join(repo, ".gitattributes"), []byte("*.bin filter=lfs\n"), 0600); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(repo, "asset.bin"), []byte("fixture lfs pointer\n"), 0600); err != nil {
			t.Fatal(err)
		}
		worktreeTestGit(t, repo, "add", ".")
		worktreeTestGit(t, repo, "commit", "--quiet", "-m", "lfs")
		worktreeTestGit(t, repo, "config", "filter.lfs.process", "git-lfs-missing-for-test filter-process")
	}
	op := func(repo string) map[string]any {
		return map[string]any{"type": "createWorktree", "project_path": filepath.Join(repo, "packages", "app"), "name": "lfs", "base_ref": "feature"}
	}
	expected, actual := worktreeRequest(t, rustClient, 30, op(rustRepo)), worktreeRequest(t, goClient, 30, op(goRepo))
	for label, outcome := range map[string]map[string]any{"Rust": expected, "Go": actual} {
		if outcome["status"] != "ok" {
			t.Fatalf("%s LFS creation: %+v", label, outcome)
		}
		worktree := outcome["payload"].(map[string]any)["result"].(map[string]any)["worktree"].(map[string]any)
		if worktree["lfs_skipped"] != true {
			t.Fatalf("%s did not report LFS fallback: %+v", label, worktree)
		}
		root := filepath.Dir(filepath.Dir(worktree["path"].(string)))
		data, err := os.ReadFile(filepath.Join(root, "asset.bin"))
		if err != nil || string(data) != "fixture lfs pointer\n" {
			t.Fatalf("%s LFS file %q %v", label, data, err)
		}
	}
}

func TestCreateWorktreeSyncsEligibleBaseLikeRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", "/dev/null")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	t.Setenv("GIT_AUTHOR_DATE", "2001-01-01T00:00:00Z")
	t.Setenv("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z")
	goClient, rustClient := worktreeOracleClients(t)
	goParent, rustParent := t.TempDir(), t.TempDir()
	goRepo, rustRepo := setupWorktreeRepo(t, goParent), setupWorktreeRepo(t, rustParent)
	before := map[string]string{}
	for _, repo := range []string{goRepo, rustRepo} {
		parent := filepath.Dir(repo)
		remote := filepath.Join(parent, "remote.git")
		worktreeTestGit(t, parent, "init", "--quiet", "--bare", "-b", "main", remote)
		worktreeTestGit(t, repo, "remote", "add", "origin", remote)
		worktreeTestGit(t, repo, "push", "--quiet", "-u", "origin", "main")
		worktreeTestGit(t, repo, "symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main")
		before[repo] = worktreeTestGit(t, repo, "rev-parse", "main")
		clone := filepath.Join(parent, "clone")
		worktreeTestGit(t, parent, "clone", "--quiet", remote, clone)
		worktreeTestGit(t, clone, "config", "user.name", "Fixture")
		worktreeTestGit(t, clone, "config", "user.email", "fixture@example.invalid")
		worktreeTestGit(t, clone, "config", "commit.gpgsign", "false")
		if err := os.WriteFile(filepath.Join(clone, "packages", "app", "file.txt"), []byte("upstream\n"), 0600); err != nil {
			t.Fatal(err)
		}
		worktreeTestGit(t, clone, "add", ".")
		worktreeTestGit(t, clone, "commit", "--quiet", "-m", "upstream")
		worktreeTestGit(t, clone, "push", "--quiet", "origin", "main")
	}
	op := func(repo string) map[string]any {
		return map[string]any{"type": "createWorktree", "project_path": filepath.Join(repo, "packages", "app"), "name": "synced", "base_ref": "main", "sync_default_branch": true}
	}
	expected, actual := worktreeRequest(t, rustClient, 40, op(rustRepo)), worktreeRequest(t, goClient, 40, op(goRepo))
	for _, item := range []struct {
		label, repo string
		outcome     map[string]any
	}{{"Rust", rustRepo, expected}, {"Go", goRepo, actual}} {
		if item.outcome["status"] != "ok" {
			t.Fatalf("%s sync: %+v", item.label, item.outcome)
		}
		worktree := item.outcome["payload"].(map[string]any)["result"].(map[string]any)["worktree"].(map[string]any)
		data, err := os.ReadFile(filepath.Join(worktree["path"].(string), "file.txt"))
		if err != nil || string(data) != "upstream\n" {
			t.Fatalf("%s synced file %q %v", item.label, data, err)
		}
		if after := worktreeTestGit(t, item.repo, "rev-parse", "main"); after == before[item.repo] {
			t.Fatalf("%s did not fast-forward", item.label)
		}
	}
}

func TestConcurrentWorktreeNameClaimPreservesExistingCheckout(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", "/dev/null")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	t.Setenv("GIT_AUTHOR_DATE", "2001-01-01T00:00:00Z")
	t.Setenv("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z")
	repo := setupWorktreeRepo(t, t.TempDir())
	name, base := "shared", "main"
	type result struct {
		created *createdWorktree
		err     error
	}
	done := make(chan result, 2)
	for i := 0; i < 2; i++ {
		go func() {
			created, err := createWorkspaceWorktree(context.Background(), filepath.Join(repo, "packages", "app"), &name, &base, false, nil)
			done <- result{created, err}
		}()
	}
	a, b := <-done, <-done
	if (a.err == nil) == (b.err == nil) {
		t.Fatalf("expected one owner: %v %v", a.err, b.err)
	}
	winner := a
	if winner.err != nil {
		winner = b
	}
	data, err := os.ReadFile(filepath.Join(winner.created.Path, "file.txt"))
	if err != nil || string(data) != "main\n" {
		t.Fatalf("winning checkout %q %v", data, err)
	}
}

func TestFailedWorktreeCreationPreservesFilesCreatedDuringAttempt(t *testing.T) {
	parent := t.TempDir()
	repo := filepath.Join(parent, "repo")
	if err := os.Mkdir(repo, 0700); err != nil {
		t.Fatal(err)
	}
	bin := t.TempDir()
	script := `#!/bin/sh
if [ "$1" = "-C" ]; then
 case "$3" in
 rev-parse) if [ "$4" = "--show-toplevel" ]; then printf '%s\n' "$WORKTREE_REPO"; else printf 'deadbeef\n'; fi;;
 worktree) printf 'worktree %s\nHEAD deadbeef\nbranch refs/heads/main\n' "$WORKTREE_REPO";;
 esac
 exit 0
fi
if [ "$1" = "worktree" ] && [ "$2" = "add" ]; then
 if [ "$4" = "--" ]; then shift; fi
 mkdir -p "$4"
 printf 'preserve' > "$4/sentinel"
 echo 'injected checkout failure' >&2
 exit 1
fi
exit 1
`
	if err := os.WriteFile(filepath.Join(bin, "git"), []byte(script), 0700); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", bin+string(os.PathListSeparator)+os.Getenv("PATH"))
	t.Setenv("WORKTREE_REPO", repo)
	name, base := "failed", "main"
	if _, err := createWorkspaceWorktree(context.Background(), repo, &name, &base, false, nil); err == nil {
		t.Fatal("failed checkout succeeded")
	}
	sentinel := filepath.Join(parent, "worktrees", "repo", name, "repo", "sentinel")
	data, err := os.ReadFile(sentinel)
	if err != nil || string(data) != "preserve" {
		t.Fatalf("failed creation discarded files: %q %v", data, err)
	}
}

func TestWorktreeLifecycleMatchesRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	t.Setenv("GIT_AUTHOR_DATE", "2001-01-01T00:00:00Z")
	t.Setenv("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z")
	goClient, rustClient := worktreeOracleClients(t)
	var results []string
	for i, client := range []*websocket.Conn{goClient, rustClient} {
		root := canonicalBranchPath(t.TempDir())
		repo := setupWorktreeRepo(t, root)
		project := filepath.Join(repo, "packages", "app")
		n := 0
		call := func(ok bool, op map[string]any) map[string]any {
			t.Helper()
			outcome := worktreeRequest(t, client, 890+n, op)
			if (outcome["status"] == "ok") != ok {
				t.Fatal(op, outcome)
			}
			data, err := json.Marshal(outcome)
			if err != nil {
				t.Fatal(err)
			}
			got := strings.ReplaceAll(string(data), root, "ROOT")
			if i == 0 {
				results = append(results, got)
			} else if got != results[n] {
				t.Errorf("%v Go %s Rust %s", op, results[n], got)
			}
			n++
			if !ok {
				return nil
			}
			return outcome["payload"].(map[string]any)["result"].(map[string]any)
		}
		write := func(name, text string) {
			t.Helper()
			if err := os.WriteFile(filepath.Join(project, name), []byte(text), 0600); err != nil {
				t.Fatal(err)
			}
		}
		write("file.txt", "staged")
		worktreeTestGit(t, project, "add", "file.txt")
		write("file.txt", "working")
		write("new.txt", "untracked")
		write(".gitignore", "excluded\n")
		write("excluded", "local")
		call(false, map[string]any{"type": "resetWorktree", "path": project, "base_ref": "main"})
		const ref = "refs/goddard/test-worktree"
		call(true, map[string]any{"type": "captureRef", "cwd": repo, "git_ref": ref})
		created := call(true, map[string]any{"type": "createWorktreeFromCheckout", "project_path": project, "name": "carry"})
		path := created["worktree"].(map[string]any)["path"].(string)
		check := func() {
			t.Helper()
			if got := worktreeTestGit(t, repo, "show", ":packages/app/file.txt"); got != "staged" {
				t.Fatal(got)
			}
			if got := worktreeTestGit(t, path, "diff", "--cached", "--name-only"); got != "" {
				t.Fatal(got)
			}
			for name, want := range map[string]string{"file.txt": "working", "new.txt": "untracked"} {
				data, err := os.ReadFile(filepath.Join(path, name))
				if err != nil || string(data) != want {
					t.Fatal(name, string(data), err)
				}
			}
			if _, err := os.Stat(filepath.Join(path, "excluded")); !os.IsNotExist(err) {
				t.Fatal("ignored file copied")
			}
		}
		check()
		ensure := map[string]any{"type": "ensureWorktree", "path": path, "project_path": project, "branch": "missing", "base_ref": ref}
		call(true, ensure)
		call(false, map[string]any{"type": "removeWorktree", "path": path})
		remove := map[string]any{"type": "removeWorktree", "path": path, "force": true}
		call(true, remove)
		call(true, ensure)
		check()
		call(true, remove)
		worktreeTestGit(t, repo, "branch", "restore")
		ensure["branch"] = "restore"
		call(true, ensure)
		check()
		call(true, map[string]any{"type": "resetWorktree", "path": path, "base_ref": "main"})
		if got := worktreeTestGit(t, path, "rev-parse", "HEAD"); got != worktreeTestGit(t, repo, "rev-parse", "main") {
			t.Fatal(got)
		}
		if got := worktreeTestGit(t, repo, "rev-parse", "restore"); got != worktreeTestGit(t, repo, "rev-parse", "feature") {
			t.Fatal("reset moved named branch")
		}
		call(true, remove)
	}
}
