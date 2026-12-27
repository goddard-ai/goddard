package friends

import (
	"context"
	"encoding/json"
	"os"
	"strings"
	"testing"
	"time"
)

func TestIrohFriendRequests(t *testing.T) {
	binary := os.Getenv("GODDARD_IROH_BIN")
	if binary == "" {
		t.Skip("set GODDARD_IROH_BIN to test Iroh")
	}
	ctx, cancel := context.WithTimeout(t.Context(), 20*time.Second)
	defer cancel()
	ports := map[string]uint16{}
	makePeer := func(name string) (*Network, string) {
		store := &Store{Dir: t.TempDir(), DefaultName: name}
		n := NewNetwork(ctx, store, binary)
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

	if err := b.store.Remove(alice); err != nil {
		t.Fatal(err)
	}
	if err := b.store.Remove(alice); err == nil {
		t.Fatal("removed absent friend")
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
