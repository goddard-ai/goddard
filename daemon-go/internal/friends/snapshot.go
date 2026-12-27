package friends

import (
	"maps"
	"slices"
	"strings"
	"time"
)

type projects struct {
	Outgoing []share `json:"outgoing"`
	Incoming []share `json:"incoming"`
	Links    []link  `json:"links"`
	Alerts   []alert `json:"alerts"`
}

type share struct {
	Peer        string  `json:"peer"`
	Name        string  `json:"name"`
	Origin      string  `json:"origin_url"`
	Repo        string  `json:"repo_path"`
	PeerSync    bool    `json:"peer_sync_enabled"`
	Sessions    bool    `json:"share_sessions"`
	Shared      uint64  `json:"shared_at_ms"`
	PeerName    string  `json:"peer_name"`
	MatchedPath *string `json:"matched_path"`
	MatchedName *string `json:"matched_name"`
	Received    uint64  `json:"received_at_ms"`
}

type link struct {
	ID       string   `json:"id"`
	Peer     string   `json:"peer"`
	Origin   string   `json:"origin_url"`
	Repo     string   `json:"repo_path"`
	AutoPush *bool    `json:"auto_push"`
	Enabled  []string `json:"enabled_branches"`
	Paused   []string `json:"paused_branches"`
	PeerSync bool     `json:"peer_sync_enabled"`
	Created  uint64   `json:"created_at_ms"`
}

type alert struct {
	ID       string   `json:"id"`
	Link     string   `json:"link_id"`
	Branch   string   `json:"branch"`
	Kind     string   `json:"kind"`
	Progress *string  `json:"in_progress"`
	Files    []string `json:"files"`
	Worktree string   `json:"worktree_path"`
	Temp     bool     `json:"temp_worktree"`
	At       uint64   `json:"at_ms"`
}

// NormalizeOrigin matches HTTPS, SSH and scp-like Git URLs for the same repository.
func NormalizeOrigin(url string) string {
	s := strings.TrimRight(strings.TrimSpace(url), "/")
	for _, prefix := range []string{"https://", "http://", "ssh://", "git://"} {
		if rest, ok := strings.CutPrefix(s, prefix); ok {
			s = rest
			break
		}
	}
	if rest, ok := strings.CutPrefix(s, "git@"); ok {
		s = strings.Replace(rest, ":", "/", 1)
	}
	return strings.ToLower(strings.TrimSuffix(strings.TrimRight(s, "/"), ".git"))
}

func branches(items []string) []string {
	slices.Sort(items)
	return append([]string{}, slices.Compact(items)...)
}

type row = map[string]any

func (s *Store) snapshot(d document, p projects) row {
	friends, incoming, outgoing := []row{}, []row{}, []row{}
	for _, key := range slices.Sorted(maps.Keys(d.Friends)) {
		f := d.Friends[key]
		last := s.probes[f.Node]
		info := row{"nodeId": f.Node, "name": f.Name, "online": last.ok && time.Since(last.at) < 30*time.Second}
		if f.Nickname != nil {
			info["nickname"] = *f.Nickname
		}
		if f.Seen != nil {
			info["lastSeenMs"] = *f.Seen
		}
		friends = append(friends, info)
	}
	for _, r := range d.Requests {
		info := row{"nodeId": r.Node, "name": r.Name, "atMs": r.At}
		if r.Incoming {
			incoming = append(incoming, info)
		} else {
			outgoing = append(outgoing, info)
		}
	}
	shared, received, links, alerts := []row{}, []row{}, []row{}, []row{}
	byID := map[string]link{}
	synced := map[[2]string]bool{}
	for _, l := range p.Links {
		byID[l.ID] = l
		synced[[2]string{l.Peer, NormalizeOrigin(l.Origin)}] = true
		links = append(links, row{
			"id": l.ID, "peerId": l.Peer, "peerName": d.name(l.Peer, ""), "originUrl": l.Origin,
			"repoPath": l.Repo, "autoPush": l.AutoPush == nil || *l.AutoPush, "enabledBranches": branches(l.Enabled),
			"pausedBranches": branches(l.Paused), "peerSyncEnabled": l.PeerSync, "createdAtMs": l.Created,
		})
	}
	for _, o := range p.Outgoing {
		shared = append(shared, row{
			"peerId": o.Peer, "peerName": d.name(o.Peer, ""), "projectName": o.Name, "originUrl": o.Origin,
			"repoPath": o.Repo, "peerSyncEnabled": o.PeerSync, "shareSessions": o.Sessions, "sharedAtMs": o.Shared,
		})
	}
	for _, i := range p.Incoming {
		received = append(received, row{
			"peerId": i.Peer, "peerName": d.name(i.Peer, i.PeerName), "projectName": i.Name, "originUrl": i.Origin,
			"matchedPath": i.MatchedPath, "matchedProjectName": i.MatchedName, "syncEnabled": synced[[2]string{i.Peer, NormalizeOrigin(i.Origin)}],
			"shareSessions": i.Sessions, "receivedAtMs": i.Received,
		})
	}
	for _, a := range p.Alerts {
		l, ok := byID[a.Link]
		if !ok {
			continue
		}
		alerts = append(alerts, row{
			"id": a.ID, "linkId": a.Link, "peerName": d.name(l.Peer, ""), "branch": a.Branch, "repoPath": l.Repo,
			"kind": a.Kind, "inProgress": a.Progress, "files": append([]string{}, a.Files...), "worktreePath": a.Worktree,
			"tempWorktree": a.Temp, "atMs": a.At,
		})
	}
	return row{
		"friendCode": s.code, "displayName": d.DisplayName, "friends": friends, "incomingRequests": incoming,
		"outgoingRequests": outgoing, "transfers": append([]transfer{}, s.transfers...), "sharedProjects": shared, "incomingShares": received,
		"syncLinks": links, "syncAlerts": alerts,
	}
}
