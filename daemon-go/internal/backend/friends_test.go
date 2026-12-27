package backend

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"slices"
	"testing"

	"github.com/goddard-ai/goddard/daemon-go/internal/friends"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func TestFriendsDesktop(t *testing.T) {
	hub, err := transport.NewHub()
	if err != nil {
		t.Fatal(err)
	}
	desktop, err := hub.Subscribe(transport.Admission{Primary: true}, "")
	if err != nil {
		t.Fatal(err)
	}
	filtered, err := hub.Subscribe(transport.Admission{Primary: true}, "session")
	if err != nil {
		t.Fatal(err)
	}
	store := &friends.Store{Dir: t.TempDir(), DefaultName: "Default", Publish: hub.BroadcastFriendsChanged}
	b := &FriendsBackend{Store: store}
	call := func(cmd, agent string) (json.RawMessage, error) {
		return b.Handle(context.Background(), transport.Request{Command: json.RawMessage(cmd)}, agent)
	}
	const get = `{"type":"getFriends"}`
	if _, err := call(get, "agent"); err == nil {
		t.Fatal("agent accessed contacts")
	}
	if _, err := call(get, ""); err != nil {
		t.Fatal(err)
	}
	for cmd, name := range map[string]string{`{"type":"setFriendDisplayName","name":"  Alex  "}`: "Alex", `{"type":"setFriendDisplayName","name":" "}`: "Default"} {
		if _, err := call(cmd, ""); err != nil {
			t.Fatal(err)
		}
		select {
		case msg := <-desktop.Messages:
			raw, err := json.Marshal(msg)
			if err != nil {
				t.Fatal(err)
			}
			var got struct {
				Type  string
				State struct{ DisplayName, FriendCode string }
			}
			if json.Unmarshal(raw, &got) != nil || got.Type != "friendsChanged" || got.State.DisplayName != name || len(got.State.FriendCode) != 68 {
				t.Fatal("wrong friends event")
			}
		default:
			t.Fatal("missing change")
		}
	}
	if len(filtered.Messages) != 0 {
		t.Fatal("contacts leaked to session")
	}
}

func TestFriendSyncConfig(t *testing.T) {
	t.Setenv("GIT_CONFIG_GLOBAL", os.DevNull)
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	repo, dir := t.TempDir(), t.TempDir()
	git := func(args ...string) { worktreeTestGit(t, repo, args...) }
	git("init", "-b", "main")
	git("-c", "user.name=Fixture", "-c", "user.email=test@example.invalid", "commit", "--allow-empty", "-m", "fixture")
	git("checkout", "-b", "topic")
	path := filepath.Join(dir, "share.json")
	raw, err := json.Marshal(map[string]any{"links": []any{map[string]any{"id": "one", "repo_path": repo, "paused_branches": []string{"topic", "main"}, "extension": true}}, "extra": true})
	if err != nil {
		t.Fatal(err)
	}
	if err = os.WriteFile(path, raw, 0600); err != nil {
		t.Fatal(err)
	}
	var published json.RawMessage
	b := &FriendsBackend{Store: &friends.Store{Dir: dir, Publish: func(state json.RawMessage) { published = state }}}
	call := func(cmd string) (json.RawMessage, error) {
		return b.Handle(context.Background(), transport.Request{Command: json.RawMessage(cmd)}, "")
	}
	check := func(want string) {
		t.Helper()
		result, err := call(`{"type":"getFriendSyncBranches","linkId":"one"}`)
		if err != nil {
			t.Fatal(err)
		}
		var got struct {
			Payload struct {
				Type, DefaultBranch string
				Branches            []string
			}
		}
		if json.Unmarshal(result, &got) != nil || got.Payload.Type != "friendSyncBranches" || got.Payload.DefaultBranch != want || !slices.Equal(got.Payload.Branches, []string{"main", "topic"}) {
			t.Fatal(string(result))
		}
	}
	check("topic")
	git("checkout", "--detach")
	check("main")
	git("update-ref", "refs/remotes/origin/topic", "HEAD")
	git("symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/topic")
	check("topic")
	if _, err = call(`{"type":"setFriendSyncConfig","linkId":"one","autoPush":false,"enabledBranches":["main",null]}`); err == nil || published != nil {
		t.Fatal("accepted malformed config")
	}
	if _, err = call(`{"type":"setFriendSyncConfig","linkId":"one","autoPush":false,"enabledBranches":["main","main"]}`); err != nil {
		t.Fatal(err)
	}
	var got struct {
		SyncLinks []struct {
			EnabledBranches, PausedBranches []string
			AutoPush                        bool
		}
	}
	if json.Unmarshal(published, &got) != nil || len(got.SyncLinks) != 1 || got.SyncLinks[0].AutoPush || !slices.Equal(got.SyncLinks[0].EnabledBranches, []string{"main"}) || !slices.Equal(got.SyncLinks[0].PausedBranches, []string{"main"}) {
		t.Fatal(string(published))
	}
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	var saved struct {
		Extra bool
		Links []struct {
			Extension bool
			Paused    []string `json:"paused_branches"`
		}
	}
	if json.Unmarshal(data, &saved) != nil || !saved.Extra || !saved.Links[0].Extension || !slices.Equal(saved.Links[0].Paused, []string{"main"}) {
		t.Fatal("lost persisted config or extensions")
	}
}

func TestFriendNickname(t *testing.T) {
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, "friends.json"), []byte(`{"friends":{"peer":{"node_id":"peer","name":"Alice","added_at_ms":1}},"requests":[]}`), 0600); err != nil {
		t.Fatal(err)
	}
	var label string
	b := FriendsBackend{Store: &friends.Store{Dir: dir}, RenameSessions: func(_ context.Context, peer, name string) error {
		if peer != "peer" {
			t.Fatal("wrong peer")
		}
		label = name
		return nil
	}}
	for _, tc := range []struct{ value, want string }{{`" Ally "`, "Ally"}, {`null`, "Alice"}, {`"Other"`, "Other"}, {`"  "`, "Alice"}} {
		cmd := json.RawMessage(`{"type":"setFriendNickname","nodeId":"peer","nickname":` + tc.value + `}`)
		if _, err := b.Handle(t.Context(), transport.Request{Command: cmd}, ""); err != nil {
			t.Fatal(err)
		}
		if label != tc.want {
			t.Fatalf("expected %q, got %q", tc.want, label)
		}
		raw, err := b.Store.State()
		if err != nil {
			t.Fatal(err)
		}
		var snap struct {
			Friends []struct {
				Name     string
				Nickname *string
			}
		}
		if json.Unmarshal(raw, &snap) != nil || len(snap.Friends) != 1 || snap.Friends[0].Name != "Alice" {
			t.Fatal("lost reported name")
		}
		nick := snap.Friends[0].Nickname
		if label == "Alice" && nick != nil || label != "Alice" && (nick == nil || *nick != label) {
			t.Fatal("wrong override")
		}
	}
}
