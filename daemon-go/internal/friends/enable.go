package friends

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"slices"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type linkSource int

const (
	incomingLink linkSource = iota
	outgoingLink
	peerLink
)

func (n *Network) EnableSync(ctx context.Context, peer, origin string) error {
	return n.enableLink(ctx, peer, origin, incomingLink)
}

func resolveLink(p projects, peer, origin string, source linkSource) (string, string, int, error) {
	i := slices.IndexFunc(p.Links, func(l link) bool { return l.Peer == peer && NormalizeOrigin(l.Origin) == NormalizeOrigin(origin) })
	if source == peerLink && i >= 0 {
		return p.Links[i].Repo, p.Links[i].Origin, i, nil
	}
	if source == incomingLink {
		if j := shareIndex(p.Incoming, peer, origin); j >= 0 && p.Incoming[j].MatchedPath != nil {
			return *p.Incoming[j].MatchedPath, p.Incoming[j].Origin, i, nil
		}
		return "", "", -1, errors.New("they don't share that repo with you")
	}
	if j := shareIndex(p.Outgoing, peer, origin); j >= 0 {
		return p.Outgoing[j].Repo, p.Outgoing[j].Origin, i, nil
	}
	return "", "", -1, errors.New("project isn't shared with that friend")
}

func (n *Network) enableLink(ctx context.Context, peer, origin string, source linkSource) error {
	// Never use a path from the wire. Resolve the local checkout again after
	// running Git outside the store lock in case the share was revoked.
	var before projects
	if err := read(filepath.Join(n.store.Dir, "share.json"), &before); err != nil {
		return err
	}
	repo, localOrigin, index, err := resolveLink(before, peer, origin, source)
	if err != nil {
		return err
	}
	if repo == "" || localOrigin == "" || !safeOrigin(localOrigin) {
		return errors.New("invalid sync repository")
	}
	enabled := []string{}
	if index < 0 {
		if n.DefaultBranch == nil {
			return errors.New("branch lookup unavailable")
		}
		branch, err := n.DefaultBranch(ctx, repo)
		if err != nil {
			return err
		}
		if branch != nil {
			enabled = append(enabled, *branch)
		}
	}
	created := false
	confirmOutgoing := false
	var linkID string
	err = n.editProjects(peer, false, func(_ document, p projects, doc map[string]json.RawMessage) error {
		path, url, i, err := resolveLink(p, peer, origin, source)
		if err != nil {
			return err
		}
		if path != repo || url != localOrigin || (index >= 0 && i < 0) {
			return errors.New("sync project changed")
		}
		var links []map[string]json.RawMessage
		if raw := doc["links"]; raw != nil {
			if err := json.Unmarshal(raw, &links); err != nil {
				return err
			}
		}
		if i < 0 {
			id, err := wireuuid.New()
			if err != nil {
				return err
			}
			auto := true
			raw, err := json.Marshal(link{ID: id, Peer: peer, Origin: url, Repo: path, AutoPush: &auto, Enabled: enabled, Paused: []string{}, PeerSync: source == peerLink, Created: uint64(time.Now().UnixMilli())})
			if err != nil {
				return err
			}
			var record map[string]json.RawMessage
			if err := json.Unmarshal(raw, &record); err != nil {
				return err
			}
			links = append(links, record)
			linkID = id
			created = true
		} else if source == peerLink {
			links[i]["peer_sync_enabled"] = json.RawMessage("true")
		}
		if source == peerLink {
			if j := shareIndex(p.Outgoing, peer, origin); j >= 0 {
				confirmOutgoing = i >= 0 && !p.Links[i].PeerSync
				var out []map[string]json.RawMessage
				if err := json.Unmarshal(doc["outgoing"], &out); err != nil {
					return err
				}
				out[j]["peer_sync_enabled"] = json.RawMessage("true")
				doc["outgoing"], err = json.Marshal(out)
				if err != nil {
					return err
				}
			}
		}
		doc["links"], err = json.Marshal(links)
		return err
	})
	if err != nil {
		return err
	}
	if created && n.jobs != nil {
		if err := n.queueSync(syncJob{id: linkID}); err != nil {
			return err
		}
	}
	// The initial offer may have arrived before the recipient opted in.
	// Confirm the first transition on the sharing side, never an already
	// confirmed link (which would echo indefinitely).
	if source != peerLink || created || confirmOutgoing {
		n.queueLinkState(peer, localOrigin)
	}
	return nil
}

// Coalesce retries and serialize enables and disables for each peer and
// origin. Read the committed state at send time so a stale enable cannot
// overtake a later revocation.
func (n *Network) queueLinkState(peer, origin string) {
	key := [2]string{peer, NormalizeOrigin(origin)}
	n.linkMu.Lock()
	if n.ctx.Err() != nil {
		n.linkMu.Unlock()
		return
	}
	if n.linkQueue == nil {
		n.linkQueue = map[[2]string]bool{}
	}
	_, running := n.linkQueue[key]
	n.linkQueue[key] = true
	if !running {
		n.linkSends.Add(1)
	}
	n.linkMu.Unlock()
	if running {
		return
	}
	go func() {
		defer n.linkSends.Done()
		for {
			n.linkMu.Lock()
			if !n.linkQueue[key] || n.ctx.Err() != nil {
				delete(n.linkQueue, key)
				n.linkMu.Unlock()
				return
			}
			n.linkQueue[key] = false
			n.linkMu.Unlock()
			p, err := n.syncState()
			if err != nil {
				continue
			}
			kind := "SyncDisabled"
			for _, l := range p.Links {
				if l.Peer == peer && NormalizeOrigin(l.Origin) == key[1] {
					kind = "SyncEnabled"
					break
				}
			}
			ctx, cancel := context.WithTimeout(n.ctx, 60*time.Second)
			_, _ = n.exchange(ctx, peer, row{kind: row{"origin_url": origin}})
			cancel()
		}
	}()
}
