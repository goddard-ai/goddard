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

type syncJob struct {
	peer, origin        string
	id, action, alertID string
	targets             []string
	poll                bool
}

func (n *Network) StartSync(g Git) {
	n.git = g
	n.jobs = make(chan syncJob, 128)
	n.worker.Add(1)
	go func() {
		defer n.worker.Done()
		poll := time.NewTicker(15 * time.Second)
		fetch := time.NewTicker(5 * time.Minute)
		defer poll.Stop()
		defer fetch.Stop()
		tips := map[Checkout]*Tips{}
		for {
			var job syncJob
			select {
			case <-n.ctx.Done():
				return
			case job = <-n.jobs:
			case <-poll.C:
				job.poll = true
			case <-fetch.C:
			}
			if n.ctx.Err() != nil {
				return
			}
			n.runSync(job, tips)
		}
	}()
}

func (n *Network) queueSync(job syncJob) error {
	select {
	case <-n.ctx.Done():
		return n.ctx.Err()
	case n.jobs <- job:
		return nil
	default:
		return errors.New("friend sync unavailable or busy")
	}
}

func (n *Network) syncState() (projects, error) {
	var p projects
	var d document
	s := n.store
	s.mu.Lock()
	defer s.mu.Unlock()
	if err := read(filepath.Join(s.Dir, "friends.json"), &d); err != nil {
		return p, err
	}
	if err := read(filepath.Join(s.Dir, "share.json"), &p); err != nil {
		return p, err
	}
	p.Links = slices.DeleteFunc(p.Links, func(l link) bool { _, ok := d.Friends[l.Peer]; return !ok })
	unknown := func(sh share) bool { _, ok := d.Friends[sh.Peer]; return !ok }
	p.Outgoing = slices.DeleteFunc(p.Outgoing, unknown)
	p.Incoming = slices.DeleteFunc(p.Incoming, unknown)
	return p, nil
}

func (n *Network) SyncNow(id, branch string) error {
	if _, err := n.store.SyncRepository(id); err != nil {
		return err
	}
	return n.queueSync(syncJob{id: id, action: "resume", targets: []string{branch}})
}

func (n *Network) AlertAction(id, action string) error {
	if action != "abort" && action != "mergeInstead" && action != "dismiss" {
		return errors.New("invalid sync alert action")
	}
	p, err := n.syncState()
	if err != nil {
		return err
	}
	for _, a := range p.Alerts {
		if a.ID == id {
			return n.queueSync(syncJob{id: a.Link, alertID: id, action: action, targets: []string{a.Branch}})
		}
	}
	if action == "dismiss" {
		return nil
	}
	return errors.New("no sync alert with that id")
}

func (n *Network) pushNotice(peer, origin string, names []string) any {
	p, err := n.syncState()
	if err != nil {
		return nil
	}
	for _, l := range p.Links {
		if l.Peer != peer || NormalizeOrigin(origin) != NormalizeOrigin(l.Origin) {
			continue
		}
		targets := []string{}
		for _, name := range l.Enabled {
			if slices.Contains(names, name) {
				targets = append(targets, name)
			}
		}
		if len(targets) > 0 && n.queueSync(syncJob{id: l.ID, targets: targets}) == nil {
			return "Ack"
		}
	}
	return nil
}

func (n *Network) sendPushNotice(l link, names []string) {
	if !safeOrigin(l.Origin) {
		return
	}
	n.sendNotice(l.Peer, row{"PushNotice": row{"origin_url": l.Origin, "branches": names}})
}
func (n *Network) sendNotice(peer string, body row) {
	n.linkMu.Lock()
	if n.ctx.Err() != nil {
		n.linkMu.Unlock()
		return
	}
	n.linkSends.Add(1)
	n.linkMu.Unlock()
	go func() {
		defer n.linkSends.Done()
		ctx, cancel := context.WithTimeout(n.ctx, 60*time.Second)
		defer cancel()
		_, _ = n.exchange(ctx, peer, body)
	}()
}

func (p projects) reviewPeers(origin string) map[string]bool {
	peers := map[string]bool{}
	key := NormalizeOrigin(origin)
	for _, l := range p.Links {
		if NormalizeOrigin(l.Origin) == key {
			peers[l.Peer] = true
		}
	}
	for _, shares := range [][]share{p.Incoming, p.Outgoing} {
		for _, sh := range shares {
			if NormalizeOrigin(sh.Origin) == key {
				peers[sh.Peer] = true
			}
		}
	}
	return peers
}

func (n *Network) notifyOrigin(origin string, body row) {
	if !safeOrigin(origin) {
		return
	}
	p, err := n.syncState()
	if err != nil {
		return
	}
	for peer := range p.reviewPeers(origin) {
		n.sendNotice(peer, body)
	}
}

func (n *Network) NotifyPush(origin string, names []string) {
	n.notifyOrigin(origin, row{"PushNotice": row{"origin_url": origin, "branches": slices.Clone(names)}})
}

func (n *Network) NotifyReview(origin string, notes bool) {
	if notes {
		n.notifyOrigin(origin, row{"RefNotice": row{"origin_url": origin, "refs": []string{"refs/notes/qa"}}})
	}
	if n.ReviewChanged != nil && safeOrigin(origin) {
		n.ReviewChanged(origin)
	}
}

// A peer can hint that QA notes changed. Only the known notes ref and local
// checkout matches are used for a fetch, regardless of other supplied refs.
func (n *Network) refreshNotes(p projects, peer, origin string) {
	if !safeOrigin(origin) || !p.reviewPeers(origin)[peer] {
		return
	}
	paths := map[string]bool{}
	key := NormalizeOrigin(origin)
	for _, l := range p.Links {
		if NormalizeOrigin(l.Origin) == key {
			paths[l.Repo] = true
		}
	}
	for _, sh := range p.Incoming {
		if sh.MatchedPath != nil && NormalizeOrigin(sh.Origin) == key {
			paths[*sh.MatchedPath] = true
		}
	}
	if n.FetchReviewNotes != nil {
		for path := range paths {
			n.FetchReviewNotes(n.ctx, path, origin)
		}
	}
	if n.ReviewChanged != nil {
		n.ReviewChanged(origin)
	}
}

func (n *Network) runSync(job syncJob, tips map[Checkout]*Tips) {
	s := n.store
	// Serialize Git effects with link teardown and settings changes. The
	// document lock stays free throughout network and subprocess work.
	s.gitMu.Lock()
	defer s.gitMu.Unlock()
	p, err := n.syncState()
	if err != nil {
		return
	}
	if job.action == "notes" {
		n.refreshNotes(p, job.peer, job.origin)
		return
	}
	active := map[Checkout]bool{}
	for _, l := range p.Links {
		if job.id != "" && l.ID != job.id {
			continue
		}
		if n.ctx.Err() != nil {
			return
		}
		c := Checkout{ID: l.ID, Repo: l.Repo, Origin: l.Origin}
		if job.alertID != "" {
			for _, a := range p.Alerts {
				if a.Link == l.ID && a.ID == job.alertID {
					c.Branch = a.Branch
					n.act(l, c, a, job.action)
				}
			}
			return
		}
		if job.poll {
			for _, a := range p.Alerts {
				if a.Link == l.ID && a.Progress != nil {
					c.Branch = a.Branch
					n.act(l, c, a, "reconcile")
				}
			}
		} else {
			if !l.PeerSync && job.id == "" {
				if safeOrigin(l.Origin) {
					n.queueLinkState(l.Peer, l.Origin)
				}
			}
			if job.action == "resume" {
				name := job.targets[0]
				if err := n.saveBranch(l, name, "resume", nil); err != nil {
					return
				}
				l.Paused = slices.DeleteFunc(l.Paused, func(b string) bool { return b == name })
			}
			if err := n.git.Fetch(n.ctx, c); err != nil {
				continue
			}
		}
		notices := []string{}
		for _, name := range l.Enabled {
			if job.targets != nil && !slices.Contains(job.targets, name) {
				continue
			}
			c.Branch = name
			active[c] = true
			if n.ctx.Err() != nil {
				return
			}
			var existing *alert
			for i, a := range p.Alerts {
				if a.Link == l.ID && a.Branch == name {
					existing = &p.Alerts[i]
					break
				}
			}
			if existing != nil && existing.Progress != nil {
				continue
			}
			paused := slices.Contains(l.Paused, name)
			if job.poll {
				if tips[c] == nil {
					tips[c] = &Tips{}
				}
				notice, err := n.git.Poll(n.ctx, c, tips[c], !paused && (l.AutoPush == nil || *l.AutoPush))
				if err == nil && notice {
					notices = append(notices, name)
				}
			} else if !paused {
				stop, err := n.git.Integrate(n.ctx, c)
				if err == nil && (stop != nil || existing != nil) {
					if stop != nil && stop.Operation == "" && existing != nil {
						continue
					}
					_ = n.saveBranch(l, name, "result", stop)
				}
			}
		}
		if len(notices) > 0 {
			n.sendPushNotice(l, notices)
		}
	}
	if job.poll {
		for c := range tips {
			if !active[c] {
				delete(tips, c)
			}
		}
	}
}

func (n *Network) act(l link, c Checkout, a alert, action string) {
	stop := Stop{Worktree: a.Worktree, Temporary: a.Temp, Files: a.Files}
	if a.Progress != nil {
		stop.Operation = *a.Progress
	}
	var result *Stop
	switch action {
	case "mergeInstead":
		var err error
		result, err = n.git.MergeInstead(n.ctx, c, stop)
		if err != nil {
			return
		}
	case "reconcile", "abort":
		if action == "reconcile" {
			done, pause, err := n.git.Reconcile(n.ctx, c, stop)
			if err != nil || !done {
				return
			}
			if pause {
				action = "abort"
			}
		}
		if a.Temp || action == "abort" && a.Progress != nil {
			if n.Cleanup == nil || n.Cleanup(n.ctx, IntegrationCleanup{Repo: l.Repo, Worktree: a.Worktree, LinkID: l.ID, Branch: a.Branch, Operation: stop.Operation, Temporary: a.Temp}) != nil {
				return
			}
		}
	case "dismiss":
	default:
		return
	}
	_ = n.saveBranch(l, c.Branch, action, result)
}

// Patch the two affected arrays together, retaining fields from newer peers.
func (n *Network) saveBranch(l link, name, action string, stop *Stop) error {
	return n.editProjects(l.Peer, false, func(_ document, p projects, doc map[string]json.RawMessage) error {
		i := slices.IndexFunc(p.Links, func(other link) bool { return other.ID == l.ID })
		if i < 0 {
			return errUnknownLink
		}
		if action == "abort" || action == "resume" {
			var links []map[string]json.RawMessage
			if err := json.Unmarshal(doc["links"], &links); err != nil {
				return err
			}
			paused := slices.DeleteFunc(p.Links[i].Paused, func(b string) bool { return b == name })
			if action == "abort" {
				paused = append(paused, name)
			}
			raw, err := json.Marshal(branches(paused))
			if err != nil {
				return err
			}
			links[i]["paused_branches"] = raw
			doc["links"], err = json.Marshal(links)
			if err != nil || action == "resume" {
				return err
			}
		}
		records := []json.RawMessage{}
		if raw := doc["alerts"]; raw != nil {
			if err := json.Unmarshal(raw, &records); err != nil {
				return err
			}
		}
		keep := records[:0]
		id := ""
		for j, a := range p.Alerts {
			if a.Link == l.ID && a.Branch == name {
				id = a.ID
				continue
			}
			keep = append(keep, records[j])
		}
		if stop != nil {
			if id == "" {
				var err error
				id, err = wireuuid.New()
				if err != nil {
					return err
				}
			}
			a := alert{ID: id, Link: l.ID, Branch: name, At: uint64(time.Now().UnixMilli()), Kind: "refusedDirtyWorktree", Worktree: stop.Worktree, Temp: stop.Temporary, Files: append([]string{}, stop.Files...)}
			if stop.Operation != "" {
				a.Kind = "conflict"
				a.Progress = &stop.Operation
			}
			raw, err := json.Marshal(a)
			if err != nil {
				return err
			}
			keep = append(keep, raw)
		}
		raw, err := json.Marshal(keep)
		doc["alerts"] = raw
		return err
	})
}

// NoteRepoActivity requests an early poll. A busy worker still polls on its timer.
func (n *Network) NoteRepoActivity() {
	_ = n.queueSync(syncJob{poll: true})
}
