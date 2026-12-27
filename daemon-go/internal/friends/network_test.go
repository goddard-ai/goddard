package friends

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/db/migrations"
)

func TestIrohFriendRequests(t *testing.T) {
	binary := os.Getenv("GODDARD_IROH_BIN")
	if binary == "" {
		t.Skip("set GODDARD_IROH_BIN to test Iroh")
	}
	ctx, cancel := context.WithTimeout(t.Context(), 20*time.Second)
	defer cancel()
	ports := map[string]uint16{}
	root := t.TempDir()
	owner, err := storage.OpenDataDirectoryOwner(root, t.Logf)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { owner.Close() })
	db, err := owner.OpenApplicationDatabase(ctx, migrations.Files)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { db.Close() })
	live := storage.NewLiveSessions(db)
	makePeer := func(name string) (*Network, string) {
		store := &Store{Dir: t.TempDir(), DefaultName: name}
		n := NewNetwork(ctx, store, binary)
		if name == "Bob" {
			store.Dir = filepath.Join(root, "share")
			n.ReceiveChat = func(ctx context.Context, id, sender, title, text string) (string, error) {
				return live.ReceiveFriendChat(ctx, store.Dir, id, sender, title, text)
			}
		}
		n.Repositories = func(context.Context) []Repository {
			if name == "Bob" {
				return []Repository{{Name: "Shared", Path: "/shared", Origin: "git@host:Owner/Repo"}}
			}
			return []Repository{{Name: "Local", Path: "/local", Origin: "https://host/owner/repo.git"}}
		}
		n.ListSessions = func(path string) []SessionSummary {
			if path != "/shared" {
				t.Error("unexpected repo path")
				return nil
			}
			return []SessionSummary{{ID: "00000000-0000-4000-8000-000000000001", Title: strings.Repeat("x", 70000), Status: "idle", CreatedAt: 123}}
		}
		n.loopback = true
		n.portFor = func(id string) uint16 { return ports[id] }
		t.Cleanup(n.Close)
		if err := n.Start(); err != nil {
			t.Fatal(err)
		}
		id := strings.TrimPrefix(store.code, "gfr-")
		ports[id] = n.ep.port
		return n, id
	}
	a, alice := makePeer("Alice")
	b, bob := makePeer("Bob")
	if err := a.Request(ctx, alice, "Alice"); err == nil || err.Error() != "that's your own friend code" {
		t.Fatal(err)
	}
	if err := a.Request(ctx, "bad", "Alice"); err == nil || err.Error() != "invalid friend code" {
		t.Fatal(err)
	}
	state := func(n *Network) document {
		var d document
		if err := read(n.store.Dir+"/friends.json", &d); err != nil {
			t.Fatal(err)
		}
		return d
	}
	for _, accept := range []bool{false, true} {
		result := make(chan error, 1)
		go func() { result <- a.Request(ctx, " gfr-"+bob+" ", "Alice") }()
		for len(state(b).Requests) == 0 {
			select {
			case err := <-result:
				t.Fatalf("request ended before decision: %v", err)
			case <-ctx.Done():
				t.Fatal("missing request")
			case <-time.After(10 * time.Millisecond):
			}
		}
		if req := state(b).Requests[0]; req.Node != alice || !req.Incoming || req.Name != "Alice" {
			t.Fatal("wrong sender")
		}
		if err := b.Respond(alice, accept); err != nil {
			t.Fatal(err)
		}
		if err := b.Respond(alice, accept); err != nil {
			t.Fatal(err)
		}
		err := <-result
		if accept && err != nil || !accept && (err == nil || err.Error() != "friend request declined") {
			t.Fatalf("decision %v: %v", accept, err)
		}
		if len(state(a).Requests) != 0 || len(state(b).Requests) != 0 {
			t.Fatal("stranded request")
		}
		if !accept && (len(state(a).Friends) != 0 || len(state(b).Friends) != 0) {
			t.Fatal("decline created friendship")
		}
	}
	if state(a).Friends[bob].Name != "Bob" || state(b).Friends[alice].Name != "Alice" {
		t.Fatal("incorrect names")
	}
	if err := a.Request(ctx, bob, "Alice"); err != nil {
		t.Fatal("repeat request", err)
	}
	if err := a.Probe(ctx, bob); err != nil {
		t.Fatal(err)
	}
	raw, err := a.store.State()
	if err != nil {
		t.Fatal(err)
	}
	var snapshot struct{ Friends []struct{ Online bool } }
	if json.Unmarshal(raw, &snapshot) != nil || len(snapshot.Friends) != 1 || !snapshot.Friends[0].Online {
		t.Fatal("missing presence")
	}

	if _, err = b.store.SetNickname(alice, "Local Alice"); err != nil {
		t.Fatal(err)
	}
	text := "  \n  " + strings.Repeat("界", 61) + "\n" + strings.Repeat("body", 20000)
	if err = a.SendChat(ctx, bob, text); err != nil {
		t.Fatal(err)
	}
	var inbound, outbound struct{ Transfers []transfer }
	for peer, result := range map[*Network]any{a: &outbound, b: &inbound} {
		raw, err := peer.store.State()
		if err != nil || json.Unmarshal(raw, result) != nil {
			t.Fatal("missing chat state", err)
		}
	}
	if len(inbound.Transfers) != 1 || len(outbound.Transfers) != 1 {
		t.Fatal("wrong transfer count")
	}
	received, sent := inbound.Transfers[0], outbound.Transfers[0]
	if sent.Status != "done" || received.Status != "done" || received.SessionID == "" || received.Title != strings.Repeat("界", 60)+"…" || sent.Title != received.Title || received.Note == nil || *received.Note != text {
		t.Fatal("incorrect chat receipt")
	}
	session, columns, err := live.BeginSessionUpdate(ctx, received.SessionID)
	if err != nil {
		t.Fatal(err)
	}
	var messages []struct{ Role, Content string }
	if columns.FriendPeerName == nil || *columns.FriendPeerName != "Local Alice" || json.Unmarshal(session["messages"], &messages) != nil || len(messages) != 1 || messages[0].Role != "assistant" || messages[0].Content != text {
		t.Fatal("delivery mismatch")
	}
	origin := "https://host/owner/repo.git"
	if _, err := a.Sessions(ctx, bob, origin); err == nil || err.Error() != "session sharing is off for that project" {
		t.Fatal("unexpected session grant", err)
	}
	if err = b.Share(ctx, alice, "/shared"); err != nil {
		t.Fatal(err)
	}
	if err = b.Share(ctx, alice, "/shared"); err == nil {
		t.Fatal("accepted duplicate share")
	}
	waitShare := func(enabled bool) {
		t.Helper()
		for {
			var p projects
			if err := read(a.store.Dir+"/share.json", &p); err != nil {
				t.Fatal(err)
			}
			if len(p.Incoming) == 1 && p.Incoming[0].Sessions == enabled {
				i := p.Incoming[0]
				if i.MatchedPath == nil || *i.MatchedPath != "/local" || i.Repo != "" || i.Name != "Shared" {
					t.Fatal("incorrect project match")
				}
				return
			}
			select {
			case <-ctx.Done():
				t.Fatal("missing project announcement")
			case <-time.After(10 * time.Millisecond):
			}
		}
	}
	waitShare(false)
	if _, err = a.Sessions(ctx, bob, origin); err == nil {
		t.Fatal("sessions on by default")
	}
	if err = b.SetSessionSharing(alice, origin, true); err != nil {
		t.Fatal(err)
	}
	waitShare(true)
	if _, err := a.Sessions(ctx, bob, "https://host/owner/private"); err == nil {
		t.Fatal("wrong origin granted")
	}
	sessions, err := a.Sessions(ctx, bob, origin)
	if err != nil || len(sessions) != 1 || len(sessions[0].Title) != 70000 || sessions[0].CreatedAt != 123 {
		t.Fatal("session list", err)
	}
	if err = b.SetSessionSharing(alice, origin, false); err != nil {
		t.Fatal(err)
	}
	if _, err = a.Sessions(ctx, bob, origin); err == nil {
		t.Fatal("revoked sessions still listed")
	}
	waitShare(false)
	if err = b.SetSessionSharing(alice, origin, true); err != nil {
		t.Fatal(err)
	}
	waitShare(true)
	if err = b.Unshare(alice, origin); err != nil {
		t.Fatal(err)
	}
	if _, err = a.Sessions(ctx, bob, origin); err == nil {
		t.Fatal("unshared project still listed")
	}
	for {
		var p projects
		if err := read(a.store.Dir+"/share.json", &p); err != nil {
			t.Fatal(err)
		}
		if len(p.Incoming) == 0 {
			break
		}
		select {
		case <-ctx.Done():
			t.Fatal("missing revocation")
		case <-time.After(10 * time.Millisecond):
		}
	}
	if err = b.Share(ctx, alice, "/shared"); err != nil {
		t.Fatal(err)
	}
	if err = b.SetSessionSharing(alice, origin, true); err != nil {
		t.Fatal(err)
	}
	waitShare(true)
	if err := b.store.Remove(alice); err != nil {
		t.Fatal(err)
	}
	if err := a.SendChat(ctx, bob, "after removal"); err == nil || live.SessionCount() != 1 {
		t.Fatal("removed contact delivered a message")
	}
	if err := b.store.Remove(alice); err == nil {
		t.Fatal("removed absent friend")
	}
	if _, err := a.Sessions(ctx, bob, origin); err == nil {
		t.Fatal("removed friend could still list sessions")
	}
	// Removal requires a fresh decision. Killing the transport while a decision
	// is outstanding must leave neither peer with a pending request.
	finished := make(chan error, 1)
	go func() { finished <- a.Request(ctx, bob, "Alice") }()
	for len(state(b).Requests) == 0 {
		select {
		case err := <-finished:
			t.Fatalf("request ended before decision: %v", err)
		case <-ctx.Done():
			t.Fatal("missing request after removal")
		case <-time.After(10 * time.Millisecond):
		}
	}
	b.ep.stop()
	<-b.ep.done
	if len(state(b).Requests) != 0 {
		t.Fatal("transport loss stranded an incoming request")
	}
	a.ep.stop()
	if err := <-finished; err == nil {
		t.Fatal("unexpected acceptance")
	}
	if len(state(a).Requests) != 0 {
		t.Fatal("transport loss stranded an outgoing request")
	}
	if err := b.Start(); err != nil || strings.TrimPrefix(b.store.code, "gfr-") != bob {
		t.Fatal("failed to recover endpoint", err)
	}
}
