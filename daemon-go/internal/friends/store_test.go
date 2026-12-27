package friends

import (
	"encoding/json"
	"os"
	"path/filepath"
	"sync"
	"testing"
)

func TestConcurrentFirstLaunch(t *testing.T) {
	dir := filepath.Join(t.TempDir(), "share")
	var wg sync.WaitGroup
	codes := make([]string, 16)
	for i := range codes {
		wg.Add(1)
		go func() {
			defer wg.Done()
			code, err := (&Store{Dir: dir}).identity()
			if err != nil {
				t.Error(err)
			}
			codes[i] = code
		}()
	}
	wg.Wait()
	for _, code := range codes {
		if len(code) != 68 || code != codes[0] {
			t.Fatal("identity changed during concurrent launch")
		}
	}
	path := filepath.Join(dir, "friends-identity.key")
	if info, err := os.Stat(path); err != nil || info.Size() != 32 || info.Mode().Perm() != 0600 {
		t.Fatal("invalid identity file")
	}
	if err := os.WriteFile(path, []byte("bad"), 0600); err != nil {
		t.Fatal(err)
	}
	if _, err := (&Store{Dir: dir}).State(); err == nil {
		t.Fatal("replaced corrupt identity")
	}
}

func TestFriendsSnapshot(t *testing.T) {
	dir := t.TempDir()
	for file, data := range map[string]string{
		"friends-identity.key": string(make([]byte, 32)),
		"friends.json":         `{"friends":{"a":{"name":"Friend","nickname":"Local","node_id":"a","added_at_ms":9}},"requests":[{"node_id":"b","name":"B","incoming":true,"at_ms":1},{"node_id":"b","name":"B","incoming":false,"at_ms":2}]}`,
		"share.json":           `{"incoming":[{"peer":"a","origin_url":"git@host:Org/test.git"}],"outgoing":[{"peer":"a","name":"App","share_sessions":true}],"links":[{"id":"l","peer":"a","origin_url":"https://host/org/test/","enabled_branches":["z","a","a"]}],"alerts":[{"link_id":"missing"},{"link_id":"l","kind":"conflict","in_progress":"merge"}]}`,
	} {
		if err := os.WriteFile(filepath.Join(dir, file), []byte(data), 0600); err != nil {
			t.Fatal(err)
		}
	}
	s := &Store{Dir: dir, DefaultName: "Me"}
	if err := s.Withdraw("b"); err != nil {
		t.Fatal(err)
	}
	if err := s.Withdraw("b"); err == nil {
		t.Fatal("withdrew incoming request")
	}
	raw, err := (&Store{Dir: dir}).State()
	if err != nil {
		t.Fatal(err)
	}
	var got struct {
		FriendCode, DisplayName                               string
		IncomingRequests, OutgoingRequests, Transfers         []row
		IncomingShares, SharedProjects, SyncAlerts, SyncLinks []row
	}
	if err := json.Unmarshal(raw, &got); err != nil {
		t.Fatal(err)
	}
	if got.FriendCode != "gfr-3b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29" || got.DisplayName != "Me" || len(got.IncomingRequests) != 1 || got.OutgoingRequests == nil || len(got.OutgoingRequests) != 0 || got.Transfers == nil {
		t.Fatal("incorrect identity or pending requests")
	}
	if len(got.SyncAlerts) != 1 || got.SyncAlerts[0]["inProgress"] != "merge" || got.IncomingShares[0]["syncEnabled"] != true || got.SharedProjects[0]["shareSessions"] != true || got.SyncLinks[0]["autoPush"] != true {
		t.Fatal("missing share or sync data")
	}
	for _, list := range [][]row{got.IncomingShares, got.SharedProjects, got.SyncAlerts, got.SyncLinks} {
		if list[0]["peerName"] != "Local" {
			t.Fatal("nickname missing")
		}
	}
	enabled, _ := json.Marshal(got.SyncLinks[0]["enabledBranches"])
	if string(enabled) != `["a","z"]` {
		t.Fatal(string(enabled))
	}
}
