package friends

import (
	"context"
	"encoding/json"
	"errors"
	"slices"
	"strings"
	"sync"
	"time"
)

type Network struct {
	FetchReviewNotes func(context.Context, string, string)
	ReviewChanged    func(string)
	sessions         sessionStreams
	linkMu           sync.Mutex
	linkSends        sync.WaitGroup
	linkQueue        map[[2]string]bool
	jobs             chan syncJob
	worker           sync.WaitGroup
	git              Git
	ReceiveFile      func(context.Context, string, string, string, string, *string, uint64) (string, error)
	downloads        sync.WaitGroup

	ReceiveChat   func(context.Context, string, string, string, string) (string, error)
	Cleanup       func(context.Context, IntegrationCleanup) error
	DefaultBranch func(context.Context, string) (*string, error)
	Repositories  func(context.Context) []Repository
	announcements announcement
	ListSessions  func(string) []SessionSummary
	store         *Store
	ctx           context.Context
	cancel        context.CancelFunc
	binary        string
	loopback      bool
	portFor       func(string) uint16
	start         sync.Mutex
	ep            *endpoint
	mu            sync.Mutex
	pending       map[string]chan any
	sending       map[string]bool
}

func NewNetwork(ctx context.Context, store *Store, binary string) *Network {
	ctx, cancel := context.WithCancel(ctx)
	return &Network{ctx: ctx, cancel: cancel, store: store, binary: binary, pending: make(map[string]chan any), sending: make(map[string]bool)}
}

func (n *Network) Close() {
	// Pair cancellation with registration of in-flight sync notifications.
	n.linkMu.Lock()
	n.cancel()
	n.linkMu.Unlock()
	n.start.Lock()
	ep := n.ep
	n.start.Unlock()
	if ep != nil {
		<-ep.done
	}
	n.downloads.Wait()
	n.worker.Wait()
	n.linkSends.Wait()
}

func (n *Network) Start() error {
	_, err := n.endpoint()
	return err
}

func (n *Network) endpoint() (*endpoint, error) {
	n.start.Lock()
	defer n.start.Unlock()
	if n.ctx.Err() != nil {
		return nil, n.ctx.Err()
	}
	if n.ep != nil {
		if n.ep.ctx.Err() == nil {
			return n.ep, nil
		}
		<-n.ep.done
	}
	n.store.mu.Lock()
	code, err := n.store.identity()
	n.store.mu.Unlock()
	if err != nil {
		return nil, err
	}
	ep, err := startEndpoint(n.ctx, n.binary, n.store.Dir, strings.TrimPrefix(code, "gfr-"), n.loopback, n)
	if err != nil {
		return nil, err
	}
	n.ep = ep
	return ep, nil
}

func (n *Network) exchange(ctx context.Context, peer string, body any) (json.RawMessage, error) {
	ep, err := n.endpoint()
	if err != nil {
		return nil, err
	}
	cmd := row{"op": "send", "peer": peer, "body": body}
	if n.loopback {
		cmd["port"] = n.portFor(peer)
	}
	reply, err := ep.call(ctx, cmd)
	return reply.Body, err
}

func (d *document) add(peer, name string) {
	now := uint64(time.Now().UnixMilli())
	d.Friends[peer] = friend{Name: name, Node: peer, Added: now, Seen: &now}
	d.Requests = slices.DeleteFunc(d.Requests, func(r request) bool { return r.Node == peer })
}

func (n *Network) receive(ctx context.Context, msg event) any {
	if string(msg.Body) == `"Ping"` {
		return "Ack"
	}
	var requestBody struct {
		RefNotice *struct {
			Origin string `json:"origin_url"`
			Refs   []string
		}
		PushNotice *struct {
			Origin   string `json:"origin_url"`
			Branches []string
		}
		Offer        *offer
		TransferDone *struct{ Ticket string }
		Chat         *chat
		SyncEnabled  *struct {
			Origin string `json:"origin_url"`
		}
		SyncDisabled *struct {
			Origin string `json:"origin_url"`
		}
		ShareProjects *struct{ Projects []sharedRepo }
		FriendRequest *struct{ Name string }
		SessionList   *struct {
			Origin string `json:"origin_url"`
		}
	}
	if json.Unmarshal(msg.Body, &requestBody) != nil {
		return nil
	}
	if hint := requestBody.RefNotice; hint != nil {
		if slices.Contains(hint.Refs, "refs/notes/qa") && n.queueSync(syncJob{action: "notes", peer: msg.Peer, origin: hint.Origin}) == nil {
			return "Ack"
		}
		return nil
	}
	if hint := requestBody.PushNotice; hint != nil {
		return n.pushNotice(msg.Peer, hint.Origin, hint.Branches)
	}
	if requestBody.Offer != nil {
		return n.receiveOffer(ctx, msg.Peer, *requestBody.Offer)
	}
	if requestBody.TransferDone != nil {
		return n.receiveDone(msg.Peer, requestBody.TransferDone.Ticket)
	}
	if requestBody.Chat != nil {
		return n.receiveChat(ctx, msg.Peer, *requestBody.Chat)
	}
	if requestBody.SyncEnabled != nil {
		if n.enableLink(ctx, msg.Peer, requestBody.SyncEnabled.Origin, peerLink) == nil {
			return "Ack"
		}
		return nil
	}
	if requestBody.SyncDisabled != nil {
		if n.disableLink("", msg.Peer, requestBody.SyncDisabled.Origin, false, false) == nil {
			return "Ack"
		}
		return nil
	}
	if requestBody.ShareProjects != nil {
		return n.receiveProjects(ctx, msg.Peer, requestBody.ShareProjects.Projects)
	}
	if requestBody.SessionList != nil {
		return n.sessionList(msg.Peer, requestBody.SessionList.Origin)
	}
	if requestBody.FriendRequest == nil {
		return nil
	}
	peer, name := msg.Peer, requestBody.FriendRequest.Name
	ch := make(chan any, 1)
	n.mu.Lock()
	var accepted any
	_, err := n.store.update(func(d *document) error {
		if _, known := d.Friends[peer]; known {
			d.add(peer, name)
			accepted = row{"FriendAccept": row{"name": d.DisplayName}}
			return nil
		}
		d.Requests = slices.DeleteFunc(d.Requests, func(r request) bool { return r.Node == peer && r.Incoming })
		d.Requests = append(d.Requests, request{Node: peer, Name: name, Incoming: true, At: uint64(time.Now().UnixMilli())})
		return nil
	})
	if err != nil || accepted != nil {
		n.mu.Unlock()
		return accepted
	}
	if prev := n.pending[peer]; prev != nil {
		prev <- "FriendDecline"
	}
	n.pending[peer] = ch
	n.mu.Unlock()
	select {
	case response := <-ch:
		return response
	case <-ctx.Done():
	case <-time.After(300 * time.Second):
	}
	n.mu.Lock()
	defer n.mu.Unlock()
	if n.pending[peer] == ch {
		delete(n.pending, peer)
		_, _ = n.store.update(func(d *document) error {
			d.Requests = slices.DeleteFunc(d.Requests, func(r request) bool { return r.Node == peer && r.Incoming })
			return nil
		})
	} else {
		select {
		case response := <-ch:
			return response
		default:
		}
	}
	return "FriendDecline"
}

func (n *Network) Respond(peer string, accept bool) error {
	n.mu.Lock()
	defer n.mu.Unlock()
	ch := n.pending[peer]
	var response any = "FriendDecline"
	_, err := n.store.update(func(d *document) error {
		index := slices.IndexFunc(d.Requests, func(r request) bool { return r.Node == peer && r.Incoming })
		if ch == nil || index < 0 {
			_, known := d.Friends[peer]
			if index < 0 && (!accept || known) {
				return nil
			}
			return errors.New("no pending request from that code")
		}
		if accept {
			d.add(peer, d.Requests[index].Name)
			response = row{"FriendAccept": row{"name": d.DisplayName}}
		} else {
			d.Requests = slices.DeleteFunc(d.Requests, func(r request) bool { return r.Node == peer })
		}
		return nil
	})
	if err == nil && ch != nil {
		delete(n.pending, peer)
		ch <- response
	}
	return err
}

func (n *Network) Request(ctx context.Context, code, name string) error {
	ep, err := n.endpoint()
	if err != nil {
		return err
	}
	parsed, err := ep.call(ctx, row{"op": "parse", "code": code})
	if err != nil {
		return err
	}
	peer := parsed.Peer
	if "gfr-"+peer == n.store.code {
		return errors.New("that's your own friend code")
	}
	n.mu.Lock()
	if n.sending[peer] {
		n.mu.Unlock()
		return errors.New("friend request already pending")
	}
	n.sending[peer] = true
	n.mu.Unlock()
	defer func() { n.mu.Lock(); delete(n.sending, peer); n.mu.Unlock() }()
	_, err = n.store.update(func(d *document) error {
		if !slices.ContainsFunc(d.Requests, func(r request) bool { return r.Node == peer && !r.Incoming }) {
			d.Requests = append(d.Requests, request{Node: peer, Name: name, At: uint64(time.Now().UnixMilli())})
		}
		return nil
	})
	if err != nil {
		return err
	}
	reply, err := n.exchange(ctx, peer, row{"FriendRequest": row{"name": name}})
	var result struct{ FriendAccept *struct{ Name string } }
	if err == nil {
		if string(reply) == `"FriendDecline"` {
			err = errors.New("friend request declined")
		} else if json.Unmarshal(reply, &result) != nil || result.FriendAccept == nil {
			err = errors.New("unexpected reply to friend request")
		}
	}
	if err != nil {
		_ = n.store.Withdraw(peer)
		return err
	}
	_, err = n.store.update(func(d *document) error { d.add(peer, result.FriendAccept.Name); return nil })
	return err
}

type probe struct {
	ok bool
	at time.Time
}

func (n *Network) Probe(ctx context.Context, peer string) error {
	n.store.mu.Lock()
	cached := n.store.probes[peer]
	n.store.mu.Unlock()
	if time.Since(cached.at) < 30*time.Second {
		_, err := n.store.update(func(*document) error { return nil })
		return err
	}
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	reply, err := n.exchange(ctx, peer, "Ping")
	ok := err == nil && string(reply) == `"Ack"`
	_, err = n.store.update(func(d *document) error {
		if n.store.probes == nil {
			n.store.probes = map[string]probe{}
		}
		n.store.probes[peer] = probe{ok, time.Now()}
		if f, found := d.Friends[peer]; found && ok {
			now := uint64(time.Now().UnixMilli())
			f.Seen = &now
			d.Friends[peer] = f
		}
		return nil
	})
	return err
}
