package friends

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"testing"
)

func TestSharedOriginPrivacy(t *testing.T) {
	for _, origin := range []string{"https://user@example.invalid/repo", "https://example.invalid/repo?x=value", "ssh://user:example@example.invalid/repo"} {
		if safeOrigin(origin) {
			t.Fatal("origin may include credentials")
		}
	}
	for _, origin := range []string{"ssh://git@example.invalid/repo", "git@example.invalid:repo", "https://example.invalid/repo"} {
		if !safeOrigin(origin) {
			t.Fatal("ordinary Git URL rejected")
		}
	}
}

func TestDisableSyncScope(t *testing.T) {
	dir := t.TempDir()
	store := &Store{Dir: dir}
	n := NewNetwork(t.Context(), store, "")
	defer n.Close()
	data := `{"friends":{"a":{"name":"A","node_id":"a"}},"requests":[]}`
	if err := os.WriteFile(filepath.Join(dir, "friends.json"), []byte(data), 0600); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(dir, "share.json")
	shares := `{"outgoing":[{"peer":"a","origin_url":"git@host:repo","peer_sync_enabled":true}],"links":[{"id":"1","peer":"a","origin_url":"git@host:repo","repo_path":"/local"},{"id":"2","peer":"b","origin_url":"git@host:repo"}],"alerts":[{"link_id":"1","branch":"main","worktree_path":"/work","in_progress":"merge"},{"link_id":"2"}]}`
	if err := os.WriteFile(path, []byte(shares), 0600); err != nil {
		t.Fatal(err)
	}
	calls := 0
	n.Cleanup = func(ctx context.Context, job IntegrationCleanup) error {
		calls++
		if job.Repo != "/local" || job.Worktree != "/work" || job.Operation != "merge" || job.LinkID != "1" || job.Branch != "main" {
			t.Fatal("unexpected cleanup")
		}
		if calls == 1 {
			return errors.New("busy")
		}
		return nil
	}
	if err := n.disableLink("", "b", "https://host/repo", false, false); err == nil {
		t.Fatal("unknown peer authorized")
	}
	if err := n.disableLink("", "a", "https://host/repo", false, false); err == nil {
		t.Fatal("lost cleanup failure")
	}
	if saved, err := os.ReadFile(path); err != nil || string(saved) != shares {
		t.Fatal("cleanup failure discarded alert")
	}
	if err := n.disableLink("", "a", "https://host/repo", false, false); err != nil {
		t.Fatal(err)
	}
	var p projects
	if err := read(path, &p); err != nil || len(p.Links) != 1 || p.Links[0].ID != "2" || len(p.Alerts) != 1 || p.Alerts[0].Link != "2" || p.Outgoing[0].PeerSync || calls != 2 {
		t.Fatal("incorrect sync teardown")
	}
}
