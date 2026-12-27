package backend

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/friends"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestFriendGit(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	ctx := t.Context()
	dir := t.TempDir()
	origin := filepath.Join(dir, "origin.git")
	worktreeTestGit(t, dir, "init", "--bare", "-b", "main", origin)
	clone := func(name string) string {
		path := filepath.Join(dir, name)
		worktreeTestGit(t, dir, "clone", origin, path)
		worktreeTestGit(t, path, "config", "user.name", "Fixture")
		worktreeTestGit(t, path, "config", "user.email", "test@example.invalid")
		return path
	}
	commit := func(path, name, data string) {
		t.Helper()
		if err := os.WriteFile(filepath.Join(path, name), []byte(data), 0600); err != nil {
			t.Fatal(err)
		}
		worktreeTestGit(t, path, "add", name)
		worktreeTestGit(t, path, "commit", "-m", data)
	}
	peer := clone("peer")
	commit(peer, "file", "base")
	worktreeTestGit(t, peer, "push", "origin", "main")
	repo := clone("repo")
	g := FriendGit{Dir: dir}
	c := friends.Checkout{ID: "test", Repo: repo, Origin: origin, Branch: "main"}
	var tips friends.Tips
	poll := func(push, want bool) {
		t.Helper()
		if got, err := g.Poll(ctx, c, &tips, push); err != nil || got != want {
			t.Fatalf("notice %v want %v: %v", got, want, err)
		}
	}
	poll(true, false)
	pull := func() *friends.Stop {
		t.Helper()
		if err := g.Fetch(ctx, c); err != nil {
			t.Fatal(err)
		}
		stop, err := g.Integrate(ctx, c)
		if err != nil {
			t.Fatal(err)
		}
		return stop
	}
	commit(peer, "file", "new")
	worktreeTestGit(t, peer, "push", "origin", "main")
	dirty := filepath.Join(repo, "untracked")
	if err := os.WriteFile(dirty, []byte("dirty"), 0600); err != nil {
		t.Fatal(err)
	}
	if stop := pull(); stop == nil || stop.Operation != "" || canonicalBranchPath(stop.Worktree) != canonicalBranchPath(repo) {
		t.Fatal("dirty checkout not refused", stop)
	}
	if err := os.Remove(dirty); err != nil {
		t.Fatal(err)
	}
	if stop := pull(); stop != nil || worktreeTestGit(t, repo, "rev-parse", "HEAD") != worktreeTestGit(t, peer, "rev-parse", "HEAD") {
		t.Fatal("fast-forward failed", stop)
	}
	commit(repo, "local", "pending")
	poll(false, false)
	poll(true, true)
	poll(true, false)
	commit(repo, "local", "manual")
	worktreeTestGit(t, repo, "push", "origin", "main")
	poll(false, true)
	poll(false, false)
	worktreeTestGit(t, peer, "pull", "--ff-only", "origin", "main")
	commit(repo, "file", "local")
	commit(peer, "file", "remote")
	worktreeTestGit(t, peer, "push", "origin", "main")
	stop := pull()
	if stop == nil || stop.Operation != "rebase" || len(stop.Files) != 1 || stop.Files[0] != "file" {
		t.Fatal("missing rebase conflict", stop)
	}
	if done, _, err := g.Reconcile(ctx, c, *stop); done || err != nil {
		t.Fatal("lost stopped integration", err)
	}
	merged, err := g.MergeInstead(ctx, c, *stop)
	if err != nil || merged == nil || merged.Operation != "merge" {
		t.Fatal("merge failed", merged, err)
	}
	worktreeTestGit(t, repo, "merge", "--abort")
	if done, pause, err := g.Reconcile(ctx, c, *merged); !done || !pause || err != nil {
		t.Fatal("external abort did not pause", err)
	}
	worktreeTestGit(t, repo, "switch", "-c", "other")
	stop = pull()
	if stop == nil || !stop.Temporary || stop.Operation != "rebase" {
		t.Fatal("missing scratch conflict", stop)
	}
	if err := FriendCleanup(dir)(ctx, friends.IntegrationCleanup{Repo: repo, Worktree: stop.Worktree, LinkID: c.ID, Branch: c.Branch, Operation: stop.Operation, Temporary: true}); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(stop.Worktree); !os.IsNotExist(err) {
		t.Fatal("scratch checkout survived abort")
	}
	worktreeTestGit(t, repo, "branch", "topic", "origin/main")
	worktreeTestGit(t, repo, "switch", "topic")
	commit(repo, "topic", "topic change")
	worktreeTestGit(t, repo, "switch", "other")
	worktreeTestGit(t, peer, "switch", "-c", "topic")
	commit(peer, "peer", "peer change")
	worktreeTestGit(t, peer, "push", "origin", "topic")
	c.Branch = "topic"
	if stop := pull(); stop != nil || worktreeTestGit(t, repo, "rev-list", "--count", "origin/topic..topic") != "1" || worktreeTestGit(t, repo, "rev-list", "--count", "topic..origin/topic") != "0" {
		t.Fatal("scratch rebase failed", stop)
	}
	c.Branch = "-bad"
	if _, err := g.Integrate(ctx, c); err == nil {
		t.Fatal("accepted option as branch")
	}
	c.Origin = filepath.Join(dir, "wrong")
	if err := g.Fetch(ctx, c); err == nil {
		t.Fatal("accepted unrelated repository")
	}
}

func TestFriendGitCommands(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	dir := t.TempDir()
	origin := filepath.Join(dir, "origin.git")
	repo := filepath.Join(dir, "repo")
	peer := filepath.Join(dir, "peer")
	worktreeTestGit(t, dir, "init", "--bare", "-b", "main", origin)
	commit := func(path, value string) {
		t.Helper()
		if err := os.WriteFile(filepath.Join(path, "file"), []byte(value), 0600); err != nil {
			t.Fatal(err)
		}
		worktreeTestGit(t, path, "add", "file")
		worktreeTestGit(t, path, "commit", "-m", value)
	}
	for _, path := range []string{peer, repo} {
		worktreeTestGit(t, dir, "clone", origin, path)
		worktreeTestGit(t, path, "config", "user.name", "Fixture")
		worktreeTestGit(t, path, "config", "user.email", "test@example.invalid")
		if path == peer {
			commit(peer, "base")
			worktreeTestGit(t, peer, "push", "origin", "main")
		}
	}
	commit(peer, "theirs")
	worktreeTestGit(t, peer, "push", "origin", "main")
	commit(repo, "ours")
	write := func(name, data string) {
		if err := os.WriteFile(filepath.Join(dir, name), []byte(data), 0600); err != nil {
			t.Fatal(err)
		}
	}
	write("friends.json", `{"friends":{"a":{"name":"A","node_id":"a"}}}`)
	write("share.json", fmt.Sprintf(`{"unknown":9007199254740993,"links":[{"id":"1","peer":"a","origin_url":%q,"repo_path":%q,"auto_push":false,"enabled_branches":["main"],"paused_branches":["main"]}]}`, origin, repo))
	start := func() *FriendsBackend {
		s := &friends.Store{Dir: dir}
		n := friends.NewNetwork(t.Context(), s, "")
		n.Cleanup = FriendCleanup(dir)
		n.StartSync(FriendGit{Dir: dir})
		t.Cleanup(n.Close)
		return &FriendsBackend{Store: s, Network: n}
	}
	b := start()
	call := func(cmd string) {
		t.Helper()
		r := transport.Request{Command: json.RawMessage(cmd)}
		if _, err := b.Handle(t.Context(), r, "agent"); err == nil {
			t.Fatal("agent accessed sync")
		}
		if _, err := b.Handle(t.Context(), r, ""); err != nil {
			t.Fatal(err)
		}
	}
	wait := func(op string, paused bool) string {
		t.Helper()
		deadline := time.Now().Add(10 * time.Second)
		for {
			data, err := os.ReadFile(filepath.Join(dir, "share.json"))
			if err != nil {
				t.Fatal(err)
			}
			var p struct {
				Alerts []struct {
					ID string
					Op string `json:"in_progress"`
				}
				Links []struct {
					Paused []string `json:"paused_branches"`
				}
				Unknown int64
			}
			if err := json.Unmarshal(data, &p); err != nil || p.Unknown != 9007199254740993 {
				t.Fatal("invalid document", err)
			}
			if len(p.Links) == 1 && slices.Contains(p.Links[0].Paused, "main") == paused {
				if op == "" && len(p.Alerts) == 0 {
					return ""
				}
				if len(p.Alerts) == 1 && p.Alerts[0].Op == op {
					return p.Alerts[0].ID
				}
			}
			if time.Now().After(deadline) {
				t.Fatalf("timed out waiting for %s: %s", op, data)
			}
			time.Sleep(10 * time.Millisecond)
		}
	}
	const now = `{"type":"friendSyncNow","linkId":"1","branch":"main"}`
	call(now)
	id := wait("rebase", false)
	b.Network.Close()
	b = start()
	call(fmt.Sprintf(`{"type":"friendSyncAlertAction","alertId":%q,"action":"mergeInstead"}`, id))
	if wait("merge", false) != id {
		t.Fatal("merge changed alert identity")
	}
	call(fmt.Sprintf(`{"type":"friendSyncAlertAction","alertId":%q,"action":"abort"}`, id))
	wait("", true)
	b.Network.Close()
	b = start()
	wait("", true)
	if worktreeTestGit(t, repo, "show", "HEAD:file") != "ours" || worktreeTestGit(t, repo, "status", "--porcelain") != "" {
		t.Fatal("abort lost local checkout")
	}
	call(now)
	wait("rebase", false)
}
