package friends

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"net/url"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"time"
)

type Repository struct{ Path, Name, Origin string }

// Only these three fields leave the host. Local checkouts and nicknames
// are never part of the peer's shared project set.
type sharedRepo struct {
	Name     string `json:"name"`
	Origin   string `json:"origin_url"`
	Sessions bool   `json:"share_sessions"`
}

type announcement struct {
	mu      sync.Mutex
	latest  map[string][]sharedRepo
	running map[string]bool
}

// Each update is a complete replacement. Serialize sends per peer so an old
// grant cannot arrive after a revocation during a slow connection.
func (n *Network) announce(peer string, projects []sharedRepo) {
	a := &n.announcements
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.latest == nil {
		a.latest = map[string][]sharedRepo{}
		a.running = map[string]bool{}
	}
	a.latest[peer] = projects
	if a.running[peer] {
		return
	}
	a.running[peer] = true
	go func() {
		for {
			a.mu.Lock()
			set, ok := a.latest[peer]
			if !ok || n.ctx.Err() != nil {
				delete(a.running, peer)
				a.mu.Unlock()
				return
			}
			delete(a.latest, peer)
			a.mu.Unlock()
			ctx, cancel := context.WithTimeout(n.ctx, 60*time.Second)
			_, _ = n.exchange(ctx, peer, row{"ShareProjects": row{"projects": set}})
			cancel()
		}
	}()
}

// Preserve unrecognized fields and the full precision of persisted timestamps.
type projectRecord = map[string]any

func safeOrigin(origin string) bool {
	if !strings.Contains(origin, "://") {
		return true
	}
	u, err := url.Parse(origin)
	if err != nil || u.RawQuery != "" || u.Fragment != "" {
		return false
	}
	if u.User == nil {
		return true
	}
	_, pass := u.User.Password()
	return !pass && u.Scheme == "ssh"
}

func (n *Network) editShares(peer, direction string, edit func(document, projects, []projectRecord) ([]projectRecord, error)) error {
	return n.editProjects(peer, direction == "outgoing", func(d document, p projects, doc map[string]json.RawMessage) error {
		var err error
		records := []projectRecord{}
		if raw := doc[direction]; raw != nil {
			decoder := json.NewDecoder(bytes.NewReader(raw))
			decoder.UseNumber()
			if err := decoder.Decode(&records); err != nil {
				return err
			}
			for _, record := range records {
				if record == nil {
					return errors.New("invalid project share")
				}
			}
		}
		records, err = edit(d, p, records)
		if err != nil {
			return err
		}
		doc[direction], err = json.Marshal(records)
		if err != nil {
			return err
		}
		return nil
	})
}

func (n *Network) editProjects(peer string, announce bool, edit func(document, projects, map[string]json.RawMessage) error) error {
	s := n.store
	s.mu.Lock()
	defer s.mu.Unlock()
	var d document
	if err := read(filepath.Join(s.Dir, "friends.json"), &d); err != nil {
		return err
	}
	if _, ok := d.Friends[peer]; !ok {
		return errors.New("no friend with that code")
	}
	if d.DisplayName == "" {
		d.DisplayName = s.DefaultName
	}
	path := filepath.Join(s.Dir, "share.json")
	doc := map[string]json.RawMessage{}
	if err := read(path, &doc); err != nil {
		return err
	}
	if doc == nil {
		return errors.New("invalid sharing document")
	}
	var p projects
	initial, err := json.Marshal(doc)
	if err != nil {
		return err
	}
	if err := json.Unmarshal(initial, &p); err != nil {
		return err
	}
	if err := edit(d, p, doc); err != nil {
		return err
	}
	data, err := json.MarshalIndent(doc, "", "  ")
	if err != nil {
		return err
	}
	p = projects{}
	if err = json.Unmarshal(data, &p); err != nil {
		return err
	}
	if err = install(path, data, false); err != nil {
		return err
	}
	s.revokeFeeds(d, p)
	if announce {
		set := []sharedRepo{}
		for _, o := range p.Outgoing {
			if o.Peer == peer && safeOrigin(o.Origin) {
				set = append(set, sharedRepo{o.Name, o.Origin, o.Sessions})
			}
		}
		n.announce(peer, set)
	}
	if s.Publish != nil {
		raw, err := json.Marshal(s.snapshot(d, p))
		if err != nil {
			return err
		}
		s.Publish(raw)
	}
	return nil
}

func (n *Network) Share(ctx context.Context, peer, path string) error {
	return n.share(ctx, peer, path, false)
}

func (n *Network) SyncProject(ctx context.Context, peer, path string) error {
	return n.share(ctx, peer, path, true)
}

func (n *Network) share(ctx context.Context, peer, path string, syncProject bool) error {
	if n.Repositories == nil {
		return errors.New("project catalog unavailable")
	}
	for _, repo := range n.Repositories(ctx) {
		if repo.Path != path {
			continue
		}
		if repo.Origin == "" {
			return errors.New("project has no origin remote")
		}
		if !safeOrigin(repo.Origin) {
			return errors.New("use an origin without embedded credentials or query parameters before sharing")
		}
		err := n.editShares(peer, "outgoing", func(_ document, p projects, records []projectRecord) ([]projectRecord, error) {
			if shareIndex(p.Outgoing, peer, repo.Origin) >= 0 {
				if syncProject {
					return records, nil
				}
				return nil, errors.New("already shared with them")
			}
			return append(records, projectRecord{"peer": peer, "name": repo.Name, "repo_path": repo.Path, "origin_url": repo.Origin, "peer_sync_enabled": false, "share_sessions": false, "shared_at_ms": time.Now().UnixMilli()}), nil
		})
		if err != nil || !syncProject {
			return err
		}
		return n.enableLink(ctx, peer, repo.Origin, outgoingLink)
	}
	return errors.New("no project at that path")
}

func shareIndex(shares []share, peer, origin string) int {
	return slices.IndexFunc(shares, func(s share) bool { return s.Peer == peer && NormalizeOrigin(s.Origin) == NormalizeOrigin(origin) })
}

func (n *Network) SetSessionSharing(peer, origin string, enabled bool) error {
	return n.editShares(peer, "outgoing", func(_ document, p projects, records []projectRecord) ([]projectRecord, error) {
		index := shareIndex(p.Outgoing, peer, origin)
		if index < 0 {
			return nil, errors.New("not shared with them")
		}
		records[index]["share_sessions"] = enabled
		return records, nil
	})
}

func (n *Network) receiveProjects(ctx context.Context, peer string, set []sharedRepo) any {
	// Never start local Git inspection on behalf of a stranger.
	n.store.mu.Lock()
	var contacts document
	err := read(filepath.Join(n.store.Dir, "friends.json"), &contacts)
	_, known := contacts.Friends[peer]
	n.store.mu.Unlock()
	if err != nil || !known {
		return nil
	}
	matched := map[string]Repository{}
	if n.Repositories != nil && len(set) > 0 {
		for _, repo := range n.Repositories(ctx) {
			normalized := NormalizeOrigin(repo.Origin)
			if _, ok := matched[normalized]; !ok && normalized != "" {
				matched[normalized] = repo
			}
		}
	}
	err = n.editShares(peer, "incoming", func(d document, p projects, records []projectRecord) ([]projectRecord, error) {
		keep := []projectRecord{}
		for i, s := range p.Incoming {
			if s.Peer != peer {
				keep = append(keep, records[i])
			}
		}
		for _, r := range set {
			record := projectRecord{"peer": peer, "peer_name": d.name(peer, ""), "name": r.Name, "origin_url": r.Origin, "share_sessions": r.Sessions, "received_at_ms": time.Now().UnixMilli()}
			if repo, ok := matched[NormalizeOrigin(r.Origin)]; ok {
				record["matched_path"] = repo.Path
				record["matched_name"] = repo.Name
			}
			keep = append(keep, record)
		}
		return keep, nil
	})
	if err != nil {
		return nil
	}
	n.disableOrphans(peer)
	return "Ack"
}

func (n *Network) Unshare(peer, origin string) error {
	err := n.editShares(peer, "outgoing", func(_ document, p projects, records []projectRecord) ([]projectRecord, error) {
		index := shareIndex(p.Outgoing, peer, origin)
		if index < 0 {
			return nil, errors.New("not shared with them")
		}
		return slices.Delete(records, index, index+1), nil
	})
	if err == nil {
		n.disableOrphans(peer)
	}
	return err
}

func (n *Network) disableOrphans(peer string) {
	var p projects
	n.store.mu.Lock()
	err := read(filepath.Join(n.store.Dir, "share.json"), &p)
	n.store.mu.Unlock()
	if err != nil {
		return
	}
	for _, l := range p.Links {
		if l.Peer == peer && shareIndex(p.Outgoing, peer, l.Origin) < 0 && shareIndex(p.Incoming, peer, l.Origin) < 0 {
			_ = n.disableLink(l.ID, peer, l.Origin, true, true)
		}
	}
}
