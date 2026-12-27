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
			created = true
		} else if source == peerLink {
			links[i]["peer_sync_enabled"] = json.RawMessage("true")
		}
		if source == peerLink {
			if j := shareIndex(p.Outgoing, peer, origin); j >= 0 {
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
	// Answer peer-initiated creation once. Acknowledging an existing
	// link must not trigger another round trip.
	if source != peerLink || created {
		go func() {
			ctx, cancel := context.WithTimeout(n.ctx, 60*time.Second)
			defer cancel()
			_, _ = n.exchange(ctx, peer, row{"SyncEnabled": row{"origin_url": localOrigin}})
		}()
	}
	return nil
}
