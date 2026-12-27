package friends

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"slices"
	"sync"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

type sessionStreams struct {
	hub      *transport.Hub
	snapshot func(context.Context, string) (map[string]json.RawMessage, error)
	mu       sync.Mutex
	watches  map[string]*sessionWatch
}

func (n *Network) SetSessionHub(hub *transport.Hub, snapshot func(context.Context, string) (map[string]json.RawMessage, error)) {
	n.sessions.hub = hub
	n.sessions.snapshot = snapshot
	n.sessions.watches = make(map[string]*sessionWatch)
}

type sessionFeed struct {
	peer, origin, repo string
	revoked            chan struct{}
}

func (f *sessionFeed) allowed(d document, p projects) bool {
	if _, ok := d.Friends[f.peer]; !ok {
		return false
	}
	i := shareIndex(p.Outgoing, f.peer, f.origin)
	return i >= 0 && p.Outgoing[i].Sessions && p.Outgoing[i].Repo == f.repo && f.repo != ""
}

// The store lock orders registration and revocation with persisted grants.
func (s *Store) revokeFeeds(d document, p projects) {
	for f := range s.feeds {
		if !f.allowed(d, p) {
			delete(s.feeds, f)
			close(f.revoked)
		}
	}
}

func (n *Network) registerFeed(f *sessionFeed, id string) bool {
	s := n.store
	s.mu.Lock()
	defer s.mu.Unlock()
	var d document
	var p projects
	if read(filepath.Join(s.Dir, "friends.json"), &d) != nil || read(filepath.Join(s.Dir, "share.json"), &p) != nil {
		return false
	}
	i := shareIndex(p.Outgoing, f.peer, f.origin)
	if i < 0 {
		return false
	}
	f.repo = p.Outgoing[i].Repo
	if !f.allowed(d, p) || !n.listed(f.repo, id) {
		return false
	}
	if s.feeds == nil {
		s.feeds = make(map[*sessionFeed]struct{})
	}
	s.feeds[f] = struct{}{}
	return true
}

func (n *Network) listed(repo, id string) bool {
	return n.ListSessions != nil && slices.ContainsFunc(n.ListSessions(repo), func(s SessionSummary) bool { return s.ID == id })
}

func (n *Network) serveFeed(ctx context.Context, e *endpoint, msg event) {
	send := func(body any) error { return e.post(ctx, row{"op": "frame", "id": msg.ID, "body": body}) }
	var request struct {
		SessionSubscribe struct {
			Origin string `json:"origin_url"`
			ID     string `json:"session_id"`
			Resume *transport.ReplayCursor
		}
	}
	if json.Unmarshal(msg.Body, &request) != nil {
		_ = send("SessionDenied")
		return
	}
	q := request.SessionSubscribe
	f := &sessionFeed{peer: msg.Peer, origin: q.Origin, revoked: make(chan struct{})}
	h := n.sessions.hub
	if h == nil || n.sessions.snapshot == nil || !n.registerFeed(f, q.ID) {
		_ = send("SessionDenied")
		return
	}
	defer func() { n.store.mu.Lock(); delete(n.store.feeds, f); n.store.mu.Unlock() }()
	admission := transport.Admission{Primary: true}
	if q.Resume != nil && q.Resume.SessionID == q.ID {
		admission.ResumeFrom = []transport.ReplayCursor{*q.Resume}
	}
	sub, err := h.Subscribe(admission, q.ID)
	if err != nil {
		_ = send("SessionDenied")
		return
	}
	defer h.Unsubscribe(sub)
	snapshot, err := n.sessions.snapshot(ctx, q.ID)
	var id string
	if err != nil || json.Unmarshal(snapshot["id"], &id) != nil || id != q.ID || !n.listed(f.repo, id) {
		_ = send("SessionDenied")
		return
	}
	select {
	case <-f.revoked:
		_ = send("SessionDenied")
		return
	default:
	}
	if send(row{"SessionSnapshot": row{"session": snapshot}}) != nil {
		return
	}
	for {
		select {
		case <-ctx.Done():
			return
		case <-f.revoked:
			_ = send("SharingRevoked")
			return
		case <-sub.Kicked:
			_ = send(nil)
			return
		case m, ok := <-sub.Messages:
			if !ok {
				_ = send(nil)
				return
			}
			if m.Type != "event" || m.SessionID != id {
				continue
			}
			select {
			case <-f.revoked:
				_ = send("SharingRevoked")
				return
			default:
			}
			if send(row{"SessionEvent": row{"event": m.SequencedEvent}}) != nil {
				return
			}
		}
	}
}

type sessionWatch struct {
	ep    *endpoint
	key   uint64
	first chan event
	done  chan struct{}
	open  bool
}

func (n *Network) Watch(ctx context.Context, peer, origin, id string) (json.RawMessage, error) {
	s := &n.sessions
	if s.hub == nil || !safeOrigin(origin) {
		return nil, errors.New("friend session unavailable")
	}
	ep, err := n.endpoint()
	if err != nil {
		return nil, err
	}
	s.mu.Lock()
	if s.watches[id] != nil {
		s.mu.Unlock()
		return nil, errors.New("already watching that session")
	}
	ep.mu.Lock()
	ep.next++
	key := ep.next
	ep.mu.Unlock()
	w := &sessionWatch{ep: ep, key: key, first: make(chan event, 1), done: make(chan struct{})}
	s.watches[id] = w
	s.mu.Unlock()
	cmd := row{"op": "watch", "peer": peer, "id": key, "body": row{"SessionSubscribe": row{"origin_url": origin, "session_id": id, "resume": nil}}}
	if n.loopback {
		cmd["port"] = n.portFor(peer)
	}
	if err := ep.post(ctx, cmd); err != nil {
		n.endWatch(id, w)
		return nil, err
	}
	// A concurrent unwatch may have reached the child before the watch.
	select {
	case <-w.done:
		_ = ep.post(ep.ctx, row{"op": "unwatch", "id": key})
	default:
	}
	select {
	case msg := <-w.first:
		if msg.Op == "denied" {
			return nil, errors.New("session sharing is off for that project")
		}
		if msg.Op != "snapshot" {
			return nil, errors.New("friend session disconnected")
		}
		return msg.Body, nil
	case <-ep.ctx.Done():
		n.endWatch(id, w)
		return nil, errDisconnected
	case <-ctx.Done():
		if n.endWatch(id, w) {
			_ = ep.post(ep.ctx, row{"op": "unwatch", "id": key})
		}
		return nil, ctx.Err()
	}
}

func (n *Network) closeWatches(ep *endpoint) {
	s := &n.sessions
	s.mu.Lock()
	defer s.mu.Unlock()
	for id, w := range s.watches {
		if w.ep == ep {
			s.finish(id, w, event{})
		}
	}
}

func (n *Network) watchFrame(ep *endpoint, msg event) {
	s := &n.sessions
	s.mu.Lock()
	defer s.mu.Unlock()
	for id, w := range s.watches {
		if w.ep != ep || w.key != msg.ID {
			continue
		}
		if msg.Op == "snapshot" && !w.open {
			var header struct{ ID string }
			if json.Unmarshal(msg.Body, &header) == nil && header.ID == id {
				w.open = true
				w.first <- msg
				return
			}
		}
		if msg.Op == "sessionEvent" && w.open {
			var item transport.SequencedEvent
			if json.Unmarshal(msg.Body, &item) == nil && item.SessionID == id {
				s.hub.EmitExternal(item)
				return
			}
		}
		s.finish(id, w, msg)
		return
	}
}

func (s *sessionStreams) finish(id string, w *sessionWatch, msg event) {
	delete(s.watches, id)
	close(w.done)
	if w.open {
		s.hub.FriendSessionClosed(id, msg.Op == "revoked")
	} else {
		if msg.Op != "denied" {
			msg = event{}
		}
		w.first <- msg
	}
}

func (n *Network) endWatch(id string, w *sessionWatch) bool {
	s := &n.sessions
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.watches[id] != w {
		return false
	}
	s.finish(id, w, event{})
	return true
}

func (n *Network) Unwatch(id string) {
	s := &n.sessions
	s.mu.Lock()
	w := s.watches[id]
	if w != nil {
		s.finish(id, w, event{})
	}
	s.mu.Unlock()
	if w != nil {
		_ = w.ep.post(w.ep.ctx, row{"op": "unwatch", "id": w.key})
	}
}
