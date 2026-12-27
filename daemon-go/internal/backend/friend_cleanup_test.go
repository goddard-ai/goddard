package backend

import (
	"os"
	"path/filepath"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/friends"
)

func TestFriendCleanup(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	repo, dir := t.TempDir(), t.TempDir()
	git := func(args ...string) { worktreeTestGit(t, repo, args...) }
	git("init", "-b", "main")
	git("-c", "user.name=Fixture", "-c", "user.email=test@example.invalid", "commit", "--allow-empty", "-m", "fixture")
	path := filepath.Join(dir, "sync", "link", "topic-work")
	git("worktree", "add", "-b", "topic/work", path)
	cleanup := FriendCleanup(dir)
	job := friends.IntegrationCleanup{Repo: repo, Worktree: path, LinkID: "other", Branch: "topic/work", Temporary: true}
	if err := cleanup(t.Context(), job); err == nil {
		t.Fatal("wrong link removed checkout")
	}
	job.LinkID = "link"
	if err := cleanup(t.Context(), job); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatal("checkout remains")
	}
}
