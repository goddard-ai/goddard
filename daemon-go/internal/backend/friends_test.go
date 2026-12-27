package backend

import (
	"context"
	"encoding/json"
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
