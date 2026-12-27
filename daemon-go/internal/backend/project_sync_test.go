package backend

import (
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/friends"
	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestProjectSyncInfoAgainstRust(t *testing.T) {
	root := t.TempDir()
	worktreeTestGit(t, root, "init", "-b", "feature/sync")
	worktreeTestGit(t, root, "remote", "add", "origin", "git@example.test:Org/Repo.git")
	goClient, rustClient := worktreeOracleClientsWithBackend(t, &WorkspaceFileBackend{})
	request := nativeRequester(t)
	cmd := map[string]any{"type": "getProjectSyncInfo", "projectPath": root}
	got, want := request(goClient, 6041, cmd), request(rustClient, 6041, cmd)
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("Go %v Rust %v", got, want)
	}
}

func TestProjectSyncCommittedChangesOnly(t *testing.T) {
	for _, origin := range []string{"git@github.com:Org/Repo.git", "ssh://git@github.com/org/repo.git", "https://GitHub.com/Org/Repo.git/", "http://github.com/org/repo/", "git://github.com/org/repo"} {
		if friends.NormalizeOrigin(origin) != "github.com/org/repo" {
			t.Fatal(origin)
		}
	}
	root := t.TempDir()
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	origin, source, target := filepath.Join(root, "origin.git"), filepath.Join(root, "source"), filepath.Join(root, "target")
	git := func(dir string, args ...string) string { return worktreeTestGit(t, dir, args...) }
	git(root, "init", "--bare", "-b", "main", origin)
	git(root, "clone", origin, source)
	write := func(dir, name, content string) {
		t.Helper()
		if err := os.WriteFile(filepath.Join(dir, name), []byte(content), 0600); err != nil {
			t.Fatal(err)
		}
	}
	check := func(dir, name, content string) {
		t.Helper()
		data, err := os.ReadFile(filepath.Join(dir, name))
		if err != nil || string(data) != content {
			t.Fatalf("%s got %q %v", name, data, err)
		}
	}
	commit := func(dir, msg string) {
		git(dir, "add", "file")
		git(dir, "-c", "user.name=Sync", "-c", "user.email=sync@example.test", "commit", "-m", msg)
	}
	live := storage.NewLiveSessions(nil)
	pushes := 0
	b := &WorkspaceFileBackend{Sessions: live, NotifyPush: func(url string, branches []string) {
		if url != origin || len(branches) != 1 || branches[0] != "main" {
			t.Fatal("wrong push notification")
		}
		pushes++
	}}
	send := func(command map[string]any, agent, wantErr string) {
		t.Helper()
		raw, _ := json.Marshal(command)
		out, err := b.Handle(t.Context(), transport.Request{Command: raw}, agent)
		if wantErr != "" {
			if err == nil || !strings.Contains(err.Error(), wantErr) {
				t.Fatalf("expected %q, got %v", wantErr, err)
			}
		} else if err != nil || string(out) != `{"status":"ok","payload":{"type":"ack"}}` {
			t.Fatalf("unexpected result %s %v", out, err)
		}
	}
	push := map[string]any{"type": "pushProjectSync", "projectPath": source, "originUrl": origin, "branch": "main"}
	pull := map[string]any{"type": "pullProjectSync", "originUrl": origin, "branch": "main", "checkOnly": false}
	write(source, "file", "base")
	commit(source, "base")
	send(push, "agent", "user authority")
	send(push, "", "")
	git(root, "clone", origin, target)
	write(source, "file", "committed")
	commit(source, "next")
	write(source, "file", "uncommitted")
	send(push, "", "")
	check(source, "file", "uncommitted")
	send(pull, "", "no project")
	live.ReplaceProjects([]storage.Project{{Path: source}, {Path: target}})
	send(pull, "", "multiple projects")
	live.ReplaceProjects([]storage.Project{{Path: source, Temporary: true}, {Path: target}})
	before := git(target, "rev-parse", "HEAD")
	write(target, "untracked", "keep")
	send(pull, "", "dirty")
	check(target, "untracked", "keep")
	if err := os.Remove(filepath.Join(target, "untracked")); err != nil {
		t.Fatal(err)
	}
	pull["branch"] = "other"
	send(pull, "", "branch changed")
	pull["branch"] = "main"
	pull["checkOnly"] = true
	send(pull, "", "")
	if git(target, "rev-parse", "HEAD") != before {
		t.Fatal("preflight changed destination")
	}
	pull["checkOnly"] = false
	send(pull, "", "")
	check(target, "file", "committed")
	write(target, "file", "diverged")
	commit(target, "local")
	commit(source, "remote")
	send(push, "", "")
	before = git(target, "rev-parse", "HEAD")
	raw, _ := json.Marshal(pull)
	if _, err := b.Handle(t.Context(), transport.Request{Command: raw}, ""); err == nil || before != git(target, "rev-parse", "HEAD") {
		t.Fatal("accepted divergent branches")
	}
	if progress, err := workspaceSyncInProgress(t.Context(), target); err != nil || progress != "" {
		t.Fatal(progress, err)
	}
	git(source, "checkout", "--detach")
	send(push, "", "checked-out branch")
	if pushes != 3 {
		t.Fatalf("expected three push notifications, got %d", pushes)
	}
}
