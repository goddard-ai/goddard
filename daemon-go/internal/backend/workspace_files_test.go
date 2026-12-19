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

func TestWorkspaceFilesOverWebSocketMatchRust(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", "/dev/null")
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	binary := os.Getenv("GODDARD_COMPAT_DAEMON")
	if binary == "" {
		t.Skip("set GODDARD_COMPAT_DAEMON to Rust daemon")
	}
	goRoot, rustRoot := t.TempDir(), t.TempDir()
	for _, root := range []string{goRoot, rustRoot} {
		if err := os.Mkdir(filepath.Join(root, "dir"), 0700); err != nil {
			t.Fatal(err)
		}
		if err := os.Mkdir(filepath.Join(root, ".git"), 0700); err != nil {
			t.Fatal(err)
		}
		if err := os.Mkdir(filepath.Join(root, "dir", "nested"), 0700); err != nil {
			t.Fatal(err)
		}
		if err := os.Symlink(filepath.Join(root, "dir"), filepath.Join(root, "dir-link")); err != nil {
			t.Fatal(err)
		}
		for name, data := range map[string][]byte{"dir/text.txt": []byte("hello\n世界\x00"), "bytes.bin": {0, 255, 3}, "empty.txt": {}, "outside.txt": []byte("linked")} {
			if err := os.WriteFile(filepath.Join(root, name), data, 0600); err != nil {
				t.Fatal(err)
			}
		}
		if err := os.Symlink(filepath.Join(root, "outside.txt"), filepath.Join(root, "dir", "link")); err != nil {
			t.Fatal(err)
		}
		f, err := os.Create(filepath.Join(root, "large.bin"))
		if err != nil {
			t.Fatal(err)
		}
		if err = f.Truncate(maxWorkspaceBinaryBytes + 1); err != nil {
			t.Fatal(err)
		}
		if err = f.Close(); err != nil {
			t.Fatal(err)
		}
	}
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	d := &transport.Dispatcher{Hub: hub, Cache: &transport.ResponseCache{}, Backend: &WorkspaceFileBackend{}}
	connection := &transport.ExperimentalConnection{Dispatcher: d, Runtime: transport.NewRuntimeQueues(d)}
	server := httptest.NewServer(&transport.Server{ProtocolVersion: 21, PrimaryToken: "fixture-token", Pair: func(context.Context, string) transport.PairDecision { return transport.PairDecision{} }, Handle: connection.Handle})
	defer server.Close()
	goClient := openFixtureClient(t, strings.TrimPrefix(server.URL, "http://"))
	defer goClient.Close()
	_ = goClient.SetReadDeadline(time.Now().Add(30 * time.Second))
	daemonRoot := t.TempDir()
	cmd := exec.Command(binary, "--bind", "127.0.0.1:0", "--parent-pid", fmt.Sprint(os.Getpid()))
	cmd.Env = []string{"HOME=" + daemonRoot, "GODDARD_DATA_DIR=" + daemonRoot, "GODDARD_DEV_DATA_DIR=" + daemonRoot, "GODDARD_DAEMON_TOKEN=fixture-token", "PATH=" + os.Getenv("PATH")}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err = cmd.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() { _ = cmd.Process.Kill(); _ = cmd.Wait() }()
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
	defer rustClient.Close()
	_ = rustClient.SetReadDeadline(time.Now().Add(30 * time.Second))
	send := func(conn *websocket.Conn, root, action, path string, id int, content *string) map[string]any {
		t.Helper()
		requestID := fmt.Sprintf("00000000-0000-4000-8000-%012d", id)
		op := map[string]any{"type": action, "root": root, "relative_path": path}
		if content != nil {
			op["content"] = *content
		}
		if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "workspace", "operation": op}}); err != nil {
			t.Fatal(err)
		}
		for {
			var message map[string]any
			if err := conn.ReadJSON(&message); err != nil {
				t.Fatal(err)
			}
			if message["type"] == "response" && message["requestId"] == requestID {
				return message["outcome"].(map[string]any)
			}
		}
	}
	cases := []struct {
		action, path string
		ok           bool
	}{
		{"readTextFile", "dir/text.txt", true}, {"readTextFile", "empty.txt", true}, {"readTextFile", "dir/./text.txt", true}, {"readTextFile", "dir/link", true},
		{"readBinaryFile", "bytes.bin", true}, {"readBinaryFile", "empty.txt", true}, {"readBinaryFile", "large.bin", false}, {"readTextFile", "bytes.bin", false},
		{"readTextFile", "../outside.txt", false}, {"readTextFile", "./outside.txt", false}, {"readTextFile", "", false}, {"readTextFile", "/tmp/absolute", false},
	}
	for i, tc := range cases {
		t.Run(fmt.Sprintf("%s_%d", tc.action, i), func(t *testing.T) {
			expected := send(rustClient, rustRoot, tc.action, tc.path, 100+i, nil)
			actual := send(goClient, goRoot, tc.action, tc.path, 100+i, nil)
			if tc.ok {
				if !reflect.DeepEqual(expected, actual) {
					t.Fatalf("Rust %+v Go %+v", expected, actual)
				}
			} else if expected["status"] != "error" || actual["status"] != "error" {
				t.Fatalf("expected errors: Rust %+v Go %+v", expected, actual)
			}
		})
	}
	for i, tc := range []struct {
		expanded bool
		suffix   string
	}{{false, ""}, {true, ""}, {true, "/."}, {true, "/dir/.."}} {
		expanded := tc.expanded
		tree := func(conn *websocket.Conn, root string, id int) map[string]any {
			t.Helper()
			requestID := fmt.Sprintf("00000000-0000-4000-8000-%012d", id)
			paths := []string{}
			if expanded {
				paths = append(paths, filepath.Join(root, "dir"), filepath.Join(root, "dir-link"))
			}
			op := map[string]any{"type": "listTree", "root": root, "expanded_paths": paths}
			if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "workspace", "operation": op}}); err != nil {
				t.Fatal(err)
			}
			for {
				var message map[string]any
				if err := conn.ReadJSON(&message); err != nil {
					t.Fatal(err)
				}
				if message["type"] == "response" && message["requestId"] == requestID {
					return message["outcome"].(map[string]any)
				}
			}
		}
		expected, actual := tree(rustClient, rustRoot+tc.suffix, 200+i), tree(goClient, goRoot+tc.suffix, 200+i)
		rustJSON, _ := json.Marshal(expected)
		goJSON, _ := json.Marshal(actual)
		if strings.ReplaceAll(string(rustJSON), rustRoot, "ROOT") != strings.ReplaceAll(string(goJSON), goRoot, "ROOT") {
			t.Fatalf("tree expanded=%v suffix=%q: Rust %s Go %s", expanded, tc.suffix, rustJSON, goJSON)
		}
	}
	browse := func(conn *websocket.Conn, path string, id int) map[string]any {
		t.Helper()
		requestID := fmt.Sprintf("00000000-0000-4000-8000-%012d", id)
		if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "workspace", "operation": map[string]any{"type": "browseDirectory", "path": path}}}); err != nil {
			t.Fatal(err)
		}
		for {
			var message map[string]any
			if err := conn.ReadJSON(&message); err != nil {
				t.Fatal(err)
			}
			if message["type"] == "response" && message["requestId"] == requestID {
				return message["outcome"].(map[string]any)
			}
		}
	}
	for i, suffix := range []string{"", "dir-link", "missing", "bytes.bin"} {
		expected, actual := browse(rustClient, filepath.Join(rustRoot, suffix), 230+i), browse(goClient, filepath.Join(goRoot, suffix), 230+i)
		if suffix == "missing" || suffix == "bytes.bin" {
			if expected["status"] != "error" || actual["status"] != "error" {
				t.Fatalf("browse error Rust %+v Go %+v", expected, actual)
			}
			continue
		}
		rustJSON, _ := json.Marshal(expected)
		goJSON, _ := json.Marshal(actual)
		rustResolved, _ := filepath.EvalSymlinks(rustRoot)
		goResolved, _ := filepath.EvalSymlinks(goRoot)
		goHome, _ := os.UserHomeDir()
		want := strings.ReplaceAll(strings.ReplaceAll(string(rustJSON), rustResolved, "ROOT"), daemonRoot, "HOME")
		got := strings.ReplaceAll(strings.ReplaceAll(string(goJSON), goResolved, "ROOT"), goHome, "HOME")
		if want != got {
			t.Fatalf("browse %q Rust %s Go %s", suffix, want, got)
		}
	}
	// Both repositories have the same base commit, a later committed file,
	// ignored content and literal metacharacters in untracked filenames.
	for _, root := range []string{goRoot, rustRoot} {
		repo := filepath.Join(root, "repo")
		if err := os.Mkdir(repo, 0700); err != nil {
			t.Fatal(err)
		}
		git := func(args ...string) {
			t.Helper()
			cmd := exec.Command("git", args...)
			cmd.Dir = repo
			if out, err := cmd.CombinedOutput(); err != nil {
				t.Fatalf("git %v: %s %v", args, out, err)
			}
		}
		git("init", "--quiet", "-b", "main")
		git("config", "user.email", "fixture@example.invalid")
		git("config", "user.name", "Fixture")
		git("config", "commit.gpgsign", "false")
		if err := os.Mkdir(filepath.Join(repo, "src"), 0700); err != nil {
			t.Fatal(err)
		}
		for name, data := range map[string]string{".gitignore": "ignored*\n", "src/base.go": "base", "root.txt": "root"} {
			if err := os.WriteFile(filepath.Join(repo, name), []byte(data), 0600); err != nil {
				t.Fatal(err)
			}
		}
		git("add", ".")
		git("commit", "--quiet", "-m", "base")
		git("checkout", "--quiet", "-b", "feature")
		if err := os.WriteFile(filepath.Join(repo, "added.txt"), []byte("new"), 0600); err != nil {
			t.Fatal(err)
		}
		git("add", "added.txt")
		git("commit", "--quiet", "-m", "later")
		for _, name := range []string{"link[1].txt", "link1.txt", "ignored.txt"} {
			if err := os.WriteFile(filepath.Join(repo, name), []byte(name), 0600); err != nil {
				t.Fatal(err)
			}
		}
	}
	list := func(conn *websocket.Conn, root string, cap int, listing any, id int) map[string]any {
		t.Helper()
		requestID := fmt.Sprintf("00000000-0000-4000-8000-%012d", id)
		op := map[string]any{"type": "listProjectFiles", "root": root, "cap": cap}
		if listing != nil {
			op["listing"] = listing
		}
		if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "workspace", "operation": op}}); err != nil {
			t.Fatal(err)
		}
		for {
			var reply map[string]any
			if err := conn.ReadJSON(&reply); err != nil {
				t.Fatal(err)
			}
			if reply["type"] == "response" && reply["requestId"] == requestID {
				return reply["outcome"].(map[string]any)
			}
		}
	}
	for i, tc := range []struct {
		cap     int
		listing any
		subdir  string
	}{
		{0, nil, "repo"}, {1, nil, "repo"}, {100, nil, "repo"},
		{100, map[string]any{"kind": "baseRef", "base_ref": "main"}, "repo"},
		{100, map[string]any{"kind": "baseRef", "base_ref": nil}, "repo"},
		{100, map[string]any{"kind": "baseRef", "base_ref": "missing"}, "repo"},
		{100, map[string]any{"kind": "baseRef", "base_ref": "main"}, "repo/src"},
		{2, map[string]any{"kind": "baseRefWithUntracked", "base_ref": "main", "paths": []string{"link[1].txt", "ignored.txt", "link[1].txt"}}, "repo"},
		{100, map[string]any{"kind": "baseRefWithUntracked", "base_ref": "main", "paths": []string{"link[1].txt", "ignored.txt", "link1.txt"}}, "repo"},
		{100, map[string]any{"kind": "baseRefWithUntracked", "base_ref": "missing", "paths": []string{"link[1].txt", "bad\x00path"}}, "repo"},
		{100, map[string]any{"kind": "baseRefWithUntracked", "base_ref": "main", "paths": []string{"src/not-here"}}, "repo/src"},
		{100, nil, "dir"},
	} {
		expected := list(rustClient, filepath.Join(rustRoot, tc.subdir), tc.cap, tc.listing, 400+i)
		actual := list(goClient, filepath.Join(goRoot, tc.subdir), tc.cap, tc.listing, 400+i)
		if !reflect.DeepEqual(expected, actual) {
			t.Fatalf("project listing %d: Rust %+v Go %+v", i, expected, actual)
		}
	}
	for i, listing := range []any{map[string]any{"kind": "invalid"}, map[string]any{"kind": "baseRefWithUntracked", "paths": nil}, map[string]any{"kind": "baseRefWithUntracked", "paths": []any{nil}}} {
		expected, actual := list(rustClient, filepath.Join(rustRoot, "repo"), 100, listing, 430+i), list(goClient, filepath.Join(goRoot, "repo"), 100, listing, 430+i)
		if expected["status"] != "error" || actual["status"] != "error" {
			t.Fatalf("invalid listing Rust %+v Go %+v", expected, actual)
		}
	}
	search := func(conn *websocket.Conn, root string, depth, cap, id int) map[string]any {
		t.Helper()
		requestID := fmt.Sprintf("00000000-0000-4000-8000-%012d", id)
		op := map[string]any{"type": "searchDirectories", "roots": []string{filepath.Join(root, "dir"), root, root}, "max_depth": depth, "cap": cap}
		if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "workspace", "operation": op}}); err != nil {
			t.Fatal(err)
		}
		for {
			var reply map[string]any
			if err := conn.ReadJSON(&reply); err != nil {
				t.Fatal(err)
			}
			if reply["type"] == "response" && reply["requestId"] == requestID {
				return reply["outcome"].(map[string]any)
			}
		}
	}
	for i, depth := range []int{0, 1, 2, 3} {
		expected, actual := search(rustClient, rustRoot, depth, 100, 450+i), search(goClient, goRoot, depth, 100, 450+i)
		rustJSON, _ := json.Marshal(expected)
		goJSON, _ := json.Marshal(actual)
		if strings.ReplaceAll(string(rustJSON), rustRoot, "ROOT") != strings.ReplaceAll(string(goJSON), goRoot, "ROOT") {
			t.Fatalf("directory search depth %d Rust %s Go %s", depth, rustJSON, goJSON)
		}
	}
	// Branch inspection is read-only, so both daemons can inspect the same
	// isolated repository and compare exact commit IDs, timestamps and paths.
	repo := filepath.Join(goRoot, "repo")
	git := func(cwd string, args ...string) string {
		t.Helper()
		cmd := exec.Command("git", args...)
		cmd.Dir = cwd
		out, err := cmd.CombinedOutput()
		if err != nil {
			t.Fatalf("git %v: %s %v", args, out, err)
		}
		return strings.TrimSpace(string(out))
	}
	branchRequest := func(conn *websocket.Conn, cwd, action string, id int, identity bool) map[string]any {
		t.Helper()
		requestID := fmt.Sprintf("00000000-0000-4000-8000-%012d", id)
		op := map[string]any{"type": action, "cwd": cwd}
		if identity {
			if action == "listWorktrees" {
				op["skip_status"] = true
			} else {
				op["identity_only"] = true
			}
		}
		if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "workspace", "operation": op}}); err != nil {
			t.Fatal(err)
		}
		for {
			var reply map[string]any
			if err := conn.ReadJSON(&reply); err != nil {
				t.Fatal(err)
			}
			if reply["type"] == "response" && reply["requestId"] == requestID {
				return reply["outcome"].(map[string]any)
			}
		}
	}
	branchID := 500
	compareBranches := func(cwd string, identity bool) map[string]any {
		t.Helper()
		var last map[string]any
		for _, action := range []string{"inspectBranchMetadata", "inspectUpstreamStatus", "inspectBranches"} {
			branchID++
			expected := branchRequest(rustClient, cwd, action, branchID, identity && action == "inspectBranchMetadata")
			actual := branchRequest(goClient, cwd, action, branchID, identity && action == "inspectBranchMetadata")
			if strings.HasSuffix(cwd, " ") && action == "inspectBranches" && expected["status"] == "error" && actual["status"] == "error" {
				last = actual
				continue
			}
			if !reflect.DeepEqual(expected, actual) {
				t.Fatalf("%s cwd=%q Rust %+v Go %+v", action, cwd, expected, actual)
			}
			last = actual
		}
		return last
	}
	compareRepo := func(cwd string) {
		t.Helper()
		for _, tc := range []struct {
			action string
			skip   bool
		}{{"gitCommonDir", false}, {"listRepoBranches", false}, {"listWorktrees", false}, {"listWorktrees", true}} {
			branchID++
			expected := branchRequest(rustClient, cwd, tc.action, branchID, tc.skip)
			actual := branchRequest(goClient, cwd, tc.action, branchID, tc.skip)
			if !reflect.DeepEqual(expected, actual) {
				t.Fatalf("%s skip=%v cwd=%q Rust %+v Go %+v", tc.action, tc.skip, cwd, expected, actual)
			}
		}
	}
	compareBranches(repo, false)
	compareRepo(repo)
	compareRepo(filepath.Join(goRoot, "dir"))
	compareBranches(filepath.Join(repo, "src"), true)
	compareBranches(filepath.Join(goRoot, "dir"), false)
	linked := filepath.Join(goRoot, "linked ")
	git(repo, "worktree", "add", "--quiet", linked, "main")
	git(repo, "update-ref", "refs/remotes/origin/feature", "HEAD")
	git(repo, "config", "remote.origin.url", "https://example.invalid/example/repo.git")
	git(repo, "config", "remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*")
	git(repo, "config", "branch.feature.remote", "origin")
	git(repo, "config", "branch.feature.merge", "refs/heads/feature")
	git(repo, "symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/feature")
	compareBranches(repo, false)
	compareRepo(repo)
	compareRepo(linked)
	git(linked, "checkout", "--quiet", "--detach", git(repo, "rev-parse", "HEAD"))
	compareBranches(linked, false)
	if err := os.WriteFile(filepath.Join(linked, "upstream.txt"), []byte("remote\n"), 0600); err != nil {
		t.Fatal(err)
	}
	git(linked, "add", "upstream.txt")
	git(linked, "commit", "--quiet", "-m", "upstream")
	newHead := git(linked, "rev-parse", "HEAD")
	git(repo, "update-ref", "refs/remotes/origin/feature", newHead)
	for _, name := range []string{"link[1].txt", "link1.txt"} {
		if err := os.Remove(filepath.Join(repo, name)); err != nil {
			t.Fatal(err)
		}
	}
	clean := compareBranches(repo, false)
	snapshot := clean["payload"].(map[string]any)["result"].(map[string]any)["snapshot"].(map[string]any)
	if snapshot["can_pull"] != true {
		t.Fatalf("clean behind checkout not pullable: %+v", snapshot)
	}
	lockPath := filepath.Join(repo, ".git", "index.lock")
	if err := os.WriteFile(lockPath, []byte(""), 0600); err != nil {
		t.Fatal(err)
	}
	locked := compareBranches(repo, false)
	lockedSnapshot := locked["payload"].(map[string]any)["result"].(map[string]any)["snapshot"].(map[string]any)
	if lockedSnapshot["can_pull"] != false {
		t.Fatalf("locked checkout pullable: %+v", lockedSnapshot)
	}
	if err := os.Remove(lockPath); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(repo, "src", "base.go"), []byte("line one\nline two\n"), 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(repo, "new-lines.txt"), []byte("one\ntwo"), 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink("new-lines.txt", filepath.Join(repo, "symlink")); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(repo, "binary.bin"), []byte{1, 0, 2, '\n'}, 0600); err != nil {
		t.Fatal(err)
	}
	large, err := os.Create(filepath.Join(repo, "too-large.txt"))
	if err != nil {
		t.Fatal(err)
	}
	if err = large.Truncate(8*1024*1024 + 1); err != nil {
		t.Fatal(err)
	}
	if err = large.Close(); err != nil {
		t.Fatal(err)
	}
	compareRepo(repo)
	dirty := compareBranches(repo, false)
	snapshot = dirty["payload"].(map[string]any)["result"].(map[string]any)["snapshot"].(map[string]any)
	if snapshot["can_pull"] != false {
		t.Fatalf("dirty checkout pullable: %+v", snapshot)
	}
	if snapshot["additions"] != float64(5) || snapshot["deletions"] != float64(1) {
		t.Fatalf("dirty line counts: %+v", snapshot)
	}
	for _, action := range []string{"inspectBranchMetadata", "inspectUpstreamStatus", "inspectBranches"} {
		branchID++
		expected := branchRequest(rustClient, filepath.Join(repo, "missing"), action, branchID, false)
		actual := branchRequest(goClient, filepath.Join(repo, "missing"), action, branchID, false)
		if expected["status"] != "error" || actual["status"] != "error" {
			t.Fatalf("missing cwd %s Rust %+v Go %+v", action, expected, actual)
		}
	}
	unborn := t.TempDir()
	git(unborn, "init", "--quiet", "-b", "main")
	compareBranches(unborn, false)
	compareRepo(unborn)
	// Mutations run in separate equivalent repositories, never on the
	// checkout shared with the read-only branch comparison above.
	t.Setenv("GIT_AUTHOR_DATE", "2001-01-01T00:00:00Z")
	t.Setenv("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z")
	goSwitch, rustSwitch := t.TempDir(), t.TempDir()
	for _, root := range []string{goSwitch, rustSwitch} {
		git(root, "init", "--quiet", "-b", "main")
		git(root, "config", "user.email", "fixture@example.invalid")
		git(root, "config", "user.name", "Fixture")
		git(root, "config", "commit.gpgsign", "false")
		if err := os.WriteFile(filepath.Join(root, "tracked.txt"), []byte("base\n"), 0600); err != nil {
			t.Fatal(err)
		}
		git(root, "add", "tracked.txt")
		git(root, "commit", "--quiet", "-m", "base")
		git(root, "branch", "feature")
	}
	checkout := func(conn *websocket.Conn, cwd, name string, create bool, id int) map[string]any {
		t.Helper()
		requestID := fmt.Sprintf("00000000-0000-4000-8000-%012d", id)
		op := map[string]any{"type": "checkoutBranch", "cwd": cwd, "branch": name, "create": create}
		if err := conn.WriteJSON(map[string]any{"type": "request", "requestId": requestID, "sessionId": fixtureID, "runtimeId": fixtureID, "command": map[string]any{"type": "workspace", "operation": op}}); err != nil {
			t.Fatal(err)
		}
		for {
			var msg map[string]any
			if err := conn.ReadJSON(&msg); err != nil {
				t.Fatal(err)
			}
			if msg["type"] == "response" && msg["requestId"] == requestID {
				return msg["outcome"].(map[string]any)
			}
		}
	}
	for _, tc := range []struct {
		name            string
		create, success bool
		id              int
	}{{"feature", false, true, 700}, {"main", false, true, 701}, {"  topic/new  ", true, true, 702}, {"bad name", true, false, 703}, {"missing", false, false, 704}, {"  topic/new  ", true, true, 702}} {
		expected, actual := checkout(rustClient, rustSwitch, tc.name, tc.create, tc.id), checkout(goClient, goSwitch, tc.name, tc.create, tc.id)
		if !tc.success {
			if expected["status"] != "error" || actual["status"] != "error" {
				t.Fatalf("checkout rejection Rust %+v Go %+v", expected, actual)
			}
			continue
		}
		rustJSON, _ := json.Marshal(expected)
		goJSON, _ := json.Marshal(actual)
		rustPath, _ := filepath.EvalSymlinks(rustSwitch)
		goPath, _ := filepath.EvalSymlinks(goSwitch)
		if strings.ReplaceAll(string(rustJSON), rustPath, "ROOT") != strings.ReplaceAll(string(goJSON), goPath, "ROOT") {
			t.Fatalf("checkout %q Rust %s Go %s", tc.name, rustJSON, goJSON)
		}
		if want, got := git(rustSwitch, "branch", "--show-current"), git(goSwitch, "branch", "--show-current"); want != got {
			t.Fatalf("checkout branch Rust %q Go %q", want, got)
		}
	}
	for _, root := range []string{goSwitch, rustSwitch} {
		git(root, "worktree", "add", "--quiet", "-b", "occupied", filepath.Join(root, "other"))
	}
	expected, actual := checkout(rustClient, rustSwitch, "occupied", false, 705), checkout(goClient, goSwitch, "occupied", false, 705)
	if expected["status"] != "error" || actual["status"] != "error" {
		t.Fatalf("occupied branch Rust %+v Go %+v", expected, actual)
	}
	for _, root := range []string{goSwitch, rustSwitch} {
		git(root, "checkout", "--quiet", "feature")
		if err := os.WriteFile(filepath.Join(root, "tracked.txt"), []byte("feature\n"), 0600); err != nil {
			t.Fatal(err)
		}
		git(root, "add", "tracked.txt")
		git(root, "commit", "--quiet", "-m", "feature")
		git(root, "checkout", "--quiet", "topic/new")
		if err := os.WriteFile(filepath.Join(root, "tracked.txt"), []byte("unsaved change\n"), 0600); err != nil {
			t.Fatal(err)
		}
	}
	expected, actual = checkout(rustClient, rustSwitch, "feature", false, 706), checkout(goClient, goSwitch, "feature", false, 706)
	if expected["status"] != "error" || actual["status"] != "error" {
		t.Fatalf("dirty checkout Rust %+v Go %+v", expected, actual)
	}
	for _, root := range []string{goSwitch, rustSwitch} {
		data, err := os.ReadFile(filepath.Join(root, "tracked.txt"))
		if err != nil || string(data) != "unsaved change\n" {
			t.Fatalf("dirty data changed: %q %v", data, err)
		}
	}
	content := "changed\nλ"
	expected = send(rustClient, rustRoot, "writeTextFile", "dir/new.txt", 300, &content)
	actual = send(goClient, goRoot, "writeTextFile", "dir/new.txt", 300, &content)
	if !reflect.DeepEqual(expected, actual) {
		t.Fatalf("write: Rust %+v Go %+v", expected, actual)
	}
	for _, root := range []string{rustRoot, goRoot} {
		data, err := os.ReadFile(filepath.Join(root, "dir", "new.txt"))
		if err != nil || string(data) != content {
			t.Fatalf("written data %q %v", data, err)
		}
	}
}

func TestWorkspaceFilesRejectAgentAuthority(t *testing.T) {
	b := &WorkspaceFileBackend{}
	root := t.TempDir()
	raw, _ := json.Marshal(map[string]any{"type": "workspace", "operation": map[string]any{"type": "writeTextFile", "root": root, "relative_path": "file", "content": "no"}})
	if _, err := b.Handle(context.Background(), transport.Request{Command: raw}, fixtureID); err == nil {
		t.Fatal("agent wrote workspace file")
	}
	if _, err := os.Stat(filepath.Join(root, "file")); !os.IsNotExist(err) {
		t.Fatalf("agent altered file: %v", err)
	}
	checkout, _ := json.Marshal(map[string]any{"type": "workspace", "operation": map[string]any{"type": "checkoutBranch", "cwd": root, "branch": "main", "create": false}})
	if _, err := b.Handle(context.Background(), transport.Request{Command: checkout}, fixtureID); err == nil {
		t.Fatal("agent reached branch mutation")
	}
}
