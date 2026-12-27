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
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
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
	reviewFetch := make(chan [2]string, 2)
	makePeer := func(name string) (*Network, string) {
		store := &Store{Dir: t.TempDir(), DefaultName: name}
		n := NewNetwork(ctx, store, binary)
		if name == "Alice" {
			n.FetchReviewNotes = func(_ context.Context, path, origin string) { reviewFetch <- [2]string{path, origin} }
		}
		n.StartSync(&recordGit{calls: make(chan Checkout, 16)})
		if name == "Bob" {
			store.Dir = filepath.Join(root, "share")
			n.ReceiveFile = func(ctx context.Context, id, sender, title, path string, note *string, total uint64) (string, error) {
				return live.ReceiveFriendFile(ctx, store.Dir, id, sender, title, path, note, total)
			}
			n.ReceiveChat = func(ctx context.Context, id, sender, title, text string) (string, error) {
				return live.ReceiveFriendChat(ctx, store.Dir, id, sender, title, text)
			}
		}
		n.DefaultBranch = func(context.Context, string) (*string, error) { branch := "main"; return &branch, nil }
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
		hub, err := transport.NewHub()
		if err != nil {
			t.Fatal(err)
		}
		n.SetSessionHub(hub, func(_ context.Context, id string) (map[string]json.RawMessage, error) {
			var snapshot map[string]json.RawMessage
			err := json.Unmarshal([]byte(`{"id":"`+id+`","title":"Shared session","project_id":"00000000-0000-4000-8000-000000000002","provider":"codex","status":"idle","runtime_mode":"auto","created_at":123,"updated_at":123}`), &snapshot)
			return snapshot, err
		})
		n.ReviewChanged = hub.BroadcastReviewChanged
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
	testTransfers(t, ctx, a, b, bob, live)
	origin := "https://host/owner/repo.git"
	if _, err := a.Sessions(ctx, bob, origin); err == nil || err.Error() != "session sharing is off for that project" {
		t.Fatal("unexpected session grant", err)
	}
	if err = a.EnableSync(ctx, bob, origin); err == nil {
		t.Fatal("enabled unshared repository")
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
	// Notes are shared before either side creates a branch sync link.
	reviewSub, err := a.sessions.hub.Subscribe(transport.Admission{Primary: true}, "")
	if err != nil {
		t.Fatal(err)
	}
	b.NotifyReview(origin, true)
	select {
	case got := <-reviewFetch:
		if got != [2]string{"/local", origin} {
			t.Fatal("wrong notes checkout", got)
		}
	case <-ctx.Done():
		t.Fatal("missing notes fetch")
	}
	select {
	case m := <-reviewSub.Messages:
		raw, err := json.Marshal(m)
		if err != nil || string(raw) != `{"type":"reviewChanged","originUrl":"https://host/owner/repo.git"}` {
			t.Fatal("review change event", string(raw), err)
		}
	case <-ctx.Done():
		t.Fatal("missing review change")
	}
	a.sessions.hub.Unsubscribe(reviewSub)
	testSyncHandshake(t, ctx, a, b, alice, bob, origin)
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
	testSessionWatch(t, ctx, a, b, alice, bob, origin, sessions[0].ID)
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
	if _, err := a.Watch(ctx, bob, origin, sessions[0].ID); err != nil {
		t.Fatal(err)
	}
	watcher, err := a.sessions.hub.Subscribe(transport.Admission{Primary: true}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer a.sessions.hub.Unsubscribe(watcher)
	if err := b.store.Remove(alice); err != nil {
		t.Fatal(err)
	}
	revoked := false
	for !revoked {
		select {
		case msg := <-watcher.Messages:
			if msg.Type == "friendSessionClosed" {
				if !msg.Revoked || msg.SessionID != sessions[0].ID {
					t.Fatal("incorrect removal reason")
				}
				revoked = true
			}
		case <-ctx.Done():
			t.Fatal("contact removal left feed open")
		}
	}
	if err := a.SendChat(ctx, bob, "after removal"); err == nil || live.SessionCount() != 3 {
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

func testTransfers(t *testing.T, ctx context.Context, a, b *Network, bob string, live *storage.LiveSessions) {
	t.Helper()
	dir := t.TempDir()
	payload := strings.Repeat("payload", 1024)
	file := filepath.Join(dir, "hello.txt")
	if err := os.WriteFile(file, []byte(payload), 0600); err != nil {
		t.Fatal(err)
	}
	note, title := "A note", "Shared fixture"
	wait := func(n *Network, index int) transfer {
		t.Helper()
		for {
			n.store.mu.Lock()
			item := n.store.transfers[index]
			n.store.mu.Unlock()
			switch item.Status {
			case "done":
				return item
			case "failed", "cancelled":
				t.Fatalf("%s transfer %d: %s", item.Direction, index, item.Status)
			}
			select {
			case <-ctx.Done():
				t.Fatalf("timed out waiting for %s transfer %d", item.Direction, index)
			case <-time.After(10 * time.Millisecond):
			}
		}
	}
	for i, path := range []string{file, dir} {
		if err := a.SendFile(ctx, bob, path, &title, &note); err != nil {
			t.Fatal(err)
		}
		receive := wait(b, i+1)
		send := wait(a, i+1)
		if send.Done != uint64(len(payload)) || receive.Total != send.Done || receive.SessionID == "" {
			t.Fatal("missing receipt")
		}
		target := filepath.Join(receive.DestDir, receive.FileName)
		if i == 1 {
			target = filepath.Join(target, "hello.txt")
		}
		data, err := os.ReadFile(target)
		if err != nil || string(data) != payload {
			t.Fatal("payload mismatch", err)
		}
		session, col, err := live.BeginSessionUpdate(ctx, receive.SessionID)
		if err != nil {
			t.Fatal(err)
		}
		if col.Title != title || string(session["quarantined"]) != "true" || string(session["environment"]) != `"sandbox"` || string(session["runtime_mode"]) != `"fullAccess"` {
			t.Fatalf("bad receipt metadata: %s %s %s", session["quarantined"], session["environment"], session["runtime_mode"])
		}
		var messages []struct {
			Content string
			Notice  struct {
				Type       string
				IsDir      bool
				EntryCount int
			}
		}
		if json.Unmarshal(session["messages"], &messages) != nil || len(messages) != 2 || messages[0].Content != note || messages[1].Notice.Type != "transferReceived" || messages[1].Notice.IsDir != (i == 1) || messages[1].Notice.EntryCount != i {
			t.Fatal("bad file receipt")
		}
	}
}

func testSyncHandshake(t *testing.T, ctx context.Context, a, b *Network, alice, bob, origin string) {
	t.Helper()
	wait := func(n *Network, path string) string {
		t.Helper()
		for {
			var p projects
			if err := read(n.store.Dir+"/share.json", &p); err != nil {
				t.Fatal(err)
			}
			if path == "" && len(p.Links) == 0 {
				return ""
			}
			if path != "" && len(p.Links) == 1 && p.Links[0].PeerSync {
				l := p.Links[0]
				if l.Repo != path || l.ID == "" || len(l.Enabled) != 1 || l.Enabled[0] != "main" || l.AutoPush == nil || !*l.AutoPush {
					t.Fatal("incorrect sync link")
				}
				if n == b && !p.Outgoing[0].PeerSync {
					t.Fatal("missing outgoing peer state")
				}
				return l.ID
			}
			select {
			case <-ctx.Done():
				t.Fatal("sync handshake timed out", path, p.Links)
			case <-time.After(10 * time.Millisecond):
			}
		}
	}
	if err := a.EnableSync(ctx, bob, origin); err != nil {
		t.Fatal(err)
	}
	id := wait(a, "/local")
	other := wait(b, "/shared")
	verifyIntegration := func() {
		t.Helper()
		select {
		case checkout := <-a.git.(*recordGit).calls:
			if checkout.ID != id || checkout.Branch != "main" || checkout.Repo != "/local" {
				t.Fatal("unexpected integration", checkout)
			}
		case <-ctx.Done():
			t.Fatal("missing integration")
		}
	}
	verifyIntegration()
	b.NotifyPush(origin, []string{"--invalid", "unconfigured", "main"})
	verifyIntegration()
	if err := b.SyncProject(ctx, alice, "/shared"); err != nil {
		t.Fatal(err)
	}
	if wait(b, "/shared") != other {
		t.Fatal("retry replaced sync link")
	}
	if err := a.DisableSync(id); err != nil {
		t.Fatal(err)
	}
	wait(b, "")
	if err := b.SyncProject(ctx, alice, "/shared"); err != nil {
		t.Fatal(err)
	}
	if err := a.EnableSync(ctx, bob, origin); err != nil {
		t.Fatal(err)
	}
	wait(a, "/local")
	wait(b, "/shared")
}

type recordGit struct{ calls chan Checkout }

func (g *recordGit) Fetch(context.Context, Checkout) error { return nil }
func (g *recordGit) Integrate(ctx context.Context, c Checkout) (*Stop, error) {
	select {
	case g.calls <- c:
		return nil, nil
	case <-ctx.Done():
		return nil, ctx.Err()
	}
}
func (g *recordGit) Reconcile(context.Context, Checkout, Stop) (bool, bool, error) {
	return false, false, nil
}
func (g *recordGit) Poll(context.Context, Checkout, *Tips, bool) (bool, error)   { return false, nil }
func (g *recordGit) MergeInstead(context.Context, Checkout, Stop) (*Stop, error) { return nil, nil }

func testSessionWatch(t *testing.T, ctx context.Context, a, b *Network, alice, bob, origin, id string) {
	t.Helper()
	const runtime = "00000000-0000-4000-8000-000000000003"
	if _, err := a.Watch(ctx, bob, origin, runtime); err == nil || err.Error() != "session sharing is off for that project" {
		t.Fatal("unlisted session", err)
	}
	viewer := a.sessions.hub
	sub, err := viewer.Subscribe(transport.Admission{Primary: true}, "")
	if err != nil {
		t.Fatal(err)
	}
	defer viewer.Unsubscribe(sub)
	host := b.sessions.hub
	host.BeginRuntime(id, runtime)
	emit := func() {
		host.Emit(id, runtime, transport.DriverEvent{Kind: "turnStarted", Payload: json.RawMessage(`{}`)}, true)
	}
	read := func(kind string, seq uint64, revoked bool) {
		t.Helper()
		select {
		case m := <-sub.Messages:
			if m.Type != kind || m.Sequence != seq || m.SessionID != id || m.Revoked != revoked || kind == "event" && (m.Event.Kind != "turnStarted" || m.RuntimeID != runtime) {
				t.Fatal("unexpected feed message", m)
			}
		case <-ctx.Done():
			t.Fatal("missing friend event", kind)
		}
	}
	watch := func() {
		t.Helper()
		raw, err := a.Watch(ctx, bob, origin, id)
		var s struct{ ID, Title string }
		if err != nil || json.Unmarshal(raw, &s) != nil || s.ID != id || s.Title != "Shared session" {
			t.Fatal("snapshot", err)
		}
	}
	emit()
	watch()
	read("event", 1, false)
	if _, err := a.Watch(ctx, bob, origin, id); err == nil {
		t.Fatal("duplicate watch")
	}
	emit()
	read("event", 2, false)
	a.Unwatch(id)
	read("friendSessionClosed", 0, false)
	watch()
	read("event", 1, false)
	read("event", 2, false)
	if err := b.SetSessionSharing(alice, origin, false); err != nil {
		t.Fatal(err)
	}
	read("friendSessionClosed", 0, true)
	if _, err := a.Watch(ctx, bob, origin, id); err == nil {
		t.Fatal("revoked session reopened")
	}
}
