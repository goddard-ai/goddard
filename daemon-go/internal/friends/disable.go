package friends

import (
	"context"
	"encoding/json"
	"path/filepath"
	"time"
)

// IntegrationCleanup describes only paths from a locally persisted sync
// alert. A remote notification can identify an origin, never a checkout.
type IntegrationCleanup struct {
	Repo, Worktree, LinkID, Branch, Operation string
	Temporary                                 bool
}

func (n *Network) DisableSync(id string) error {
	if id == "" {
		return errUnknownLink
	}
	return n.disableLink(id, "", "", false, true)
}

func (n *Network) disableLink(id, peer, origin string, orphanOnly, notify bool) error {
	s := n.store
	s.mu.Lock()
	defer s.mu.Unlock()
	path := filepath.Join(s.Dir, "share.json")
	var doc map[string]json.RawMessage
	if err := read(path, &doc); err != nil {
		return err
	}
	initial, err := json.Marshal(doc)
	if err != nil {
		return err
	}
	var p projects
	if err := json.Unmarshal(initial, &p); err != nil {
		return err
	}
	var d document
	if err := read(filepath.Join(s.Dir, "friends.json"), &d); err != nil {
		return err
	}
	if d.DisplayName == "" {
		d.DisplayName = s.DefaultName
	}
	if peer != "" {
		if _, ok := d.Friends[peer]; !ok {
			return errUnknownLink
		}
	}
	var target *link
	for i, l := range p.Links {
		if (peer == "" || l.Peer == peer && NormalizeOrigin(l.Origin) == NormalizeOrigin(origin)) && (id == "" || l.ID == id) {
			target = &p.Links[i]
			break
		}
	}
	if target != nil {
		id, peer, origin = target.ID, target.Peer, target.Origin
	} else if notify {
		return errUnknownLink
	}
	out := shareIndex(p.Outgoing, peer, origin)
	if orphanOnly && (out >= 0 || shareIndex(p.Incoming, peer, origin) >= 0) {
		return nil
	}
	if target == nil && out < 0 {
		return nil
	}
	for _, key := range []string{"links", "alerts", "outgoing"} {
		if doc[key] == nil {
			continue
		}
		var entries []map[string]json.RawMessage
		if err := json.Unmarshal(doc[key], &entries); err != nil {
			return err
		}
		keep := entries[:0]
		for i, entry := range entries {
			if key == "links" && target != nil && p.Links[i].ID == id {
				continue
			}
			if key == "alerts" && target != nil && p.Alerts[i].Link == id {
				continue
			}
			if key == "outgoing" && i == out && entry != nil {
				entry["peer_sync_enabled"] = json.RawMessage("false")
			}
			keep = append(keep, entry)
		}
		raw, err := json.Marshal(keep)
		if err != nil {
			return err
		}
		doc[key] = raw
	}
	data, err := json.MarshalIndent(doc, "", "  ")
	if err != nil {
		return err
	}
	if target != nil && n.Cleanup != nil {
		for _, a := range p.Alerts {
			if a.Link != id || a.Progress == nil && !a.Temp {
				continue
			}
			job := IntegrationCleanup{Repo: target.Repo, Worktree: a.Worktree, LinkID: id, Branch: a.Branch, Temporary: a.Temp}
			if a.Progress != nil {
				job.Operation = *a.Progress
			}
			if err := n.Cleanup(n.ctx, job); err != nil {
				return err
			}
		}
	}
	if err = install(path, data, false); err != nil {
		return err
	}
	if s.Publish != nil {
		var saved projects
		if err = json.Unmarshal(data, &saved); err != nil {
			return err
		}
		raw, err := json.Marshal(d.snapshot(s.code, saved, s.probes))
		if err != nil {
			return err
		}
		s.Publish(raw)
	}
	if _, known := d.Friends[peer]; known && notify && safeOrigin(origin) {
		go func() {
			ctx, cancel := context.WithTimeout(n.ctx, 60*time.Second)
			defer cancel()
			_, _ = n.exchange(ctx, peer, row{"SyncDisabled": row{"origin_url": origin}})
		}()
	}
	return nil
}
