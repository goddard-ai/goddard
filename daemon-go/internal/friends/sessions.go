package friends

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"time"
)

// SessionSummary is the complete allowlist for a remote session listing.
// In particular, no transcript, local path or provider credentials cross it.
type SessionSummary struct {
	ID          string  `json:"sessionId"`
	Title       string  `json:"title"`
	AutoTitle   *string `json:"autoTitle,omitempty"`
	Status      string  `json:"status"`
	CreatedAt   uint64  `json:"createdAt"`
	LastReplyAt *uint64 `json:"lastReplyAt,omitempty"`
}

func (n *Network) Sessions(ctx context.Context, peer, origin string) ([]SessionSummary, error) {
	reply, err := n.exchange(ctx, peer, row{"SessionList": row{"origin_url": origin}})
	if err != nil {
		return nil, err
	}
	if string(reply) == `"SessionDenied"` {
		return nil, errors.New("session sharing is off for that project")
	}
	var result struct {
		SessionListReply struct{ Sessions []SessionSummary }
	}
	if json.Unmarshal(reply, &result) != nil || result.SessionListReply.Sessions == nil {
		return nil, errors.New("unexpected reply to session list")
	}
	return result.SessionListReply.Sessions, nil
}

func (n *Network) sessionList(peer, origin string) any {
	s := n.store
	s.mu.Lock()
	defer s.mu.Unlock()
	var d document
	path := filepath.Join(s.Dir, "friends.json")
	if read(path, &d) != nil {
		return nil
	}
	f, ok := d.Friends[peer]
	if !ok {
		return nil
	}
	now := uint64(time.Now().UnixMilli())
	f.Seen = &now
	d.Friends[peer] = f
	if d.Requests == nil {
		d.Requests = []request{}
	}
	if raw, err := json.MarshalIndent(d, "", "  "); err == nil {
		_ = install(path, raw, false)
	}
	var p projects
	if n.ListSessions == nil || read(filepath.Join(s.Dir, "share.json"), &p) != nil {
		return "SessionDenied"
	}
	for _, share := range p.Outgoing {
		if share.Peer != peer || !share.Sessions || share.Repo == "" || NormalizeOrigin(share.Origin) != NormalizeOrigin(origin) {
			continue
		}
		summaries := n.ListSessions(share.Repo)
		if summaries == nil {
			summaries = []SessionSummary{}
		}
		return row{"SessionListReply": row{"sessions": summaries}}
	}
	return "SessionDenied"
}
