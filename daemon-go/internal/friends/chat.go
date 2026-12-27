package friends

import (
	"context"
	"errors"
	"strings"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type transfer struct {
	ticket    string
	stop      context.CancelFunc
	ID        string  `json:"id"`
	Direction string  `json:"direction"`
	PeerID    string  `json:"peerId"`
	PeerName  string  `json:"peerName"`
	Title     string  `json:"title"`
	FileName  string  `json:"fileName,omitempty"`
	Note      *string `json:"note"`
	Status    string  `json:"status"`
	Done      uint64  `json:"bytesDone"`
	Total     uint64  `json:"bytesTotal"`
	DestDir   string  `json:"destDir,omitempty"`
	SessionID string  `json:"sessionId,omitempty"`
}

type chat struct {
	Name  string `json:"name"`
	Title string `json:"title"`
	Text  string `json:"text"`
}

func chatTitle(text string) string {
	for line := range strings.SplitSeq(text, "\n") {
		line = strings.TrimSpace(line)
		if line == "" {
			continue
		}
		chars := []rune(line)
		if len(chars) > 60 {
			return string(chars[:60]) + "…"
		}
		return line
	}
	return "message"
}

func (s *Store) updateTransfer(id string, change func(*transfer)) error {
	_, err := s.withDocuments(false, func(*document) error {
		for i := range s.transfers {
			if s.transfers[i].ID == id {
				change(&s.transfers[i])
				break
			}
		}
		return nil
	})
	return err
}

func (s *Store) CancelTransfer(id string) error {
	return s.updateTransfer(id, func(t *transfer) {
		t.Status = "cancelled"
		if t.stop != nil {
			t.stop()
			t.stop = nil
		}
	})
}

func (n *Network) SendChat(ctx context.Context, peer, text string) error {
	id, err := wireuuid.New()
	if err != nil {
		return err
	}
	body := chat{Text: text, Title: chatTitle(text)}
	_, err = n.store.withDocuments(false, func(d *document) error {
		f, known := d.Friends[peer]
		if !known {
			return errors.New("no friend with that code")
		}
		body.Name = d.DisplayName
		n.store.transfers = append(n.store.transfers, transfer{ID: id, Direction: "outgoing", PeerID: peer, PeerName: f.Name, Title: body.Title, Note: &text, Status: "transferring"})
		return nil
	})
	if err != nil {
		return err
	}
	ctx, cancel := context.WithTimeout(ctx, 60*time.Second)
	defer cancel()
	reply, err := n.exchange(ctx, peer, row{"Chat": body})
	if errors.Is(err, context.DeadlineExceeded) {
		err = errors.New("message send timed out")
	}
	if err == nil && string(reply) != `"Ack"` {
		err = errors.New("unexpected reply to chat message")
	}
	changed := n.store.updateTransfer(id, func(t *transfer) {
		if t.Status == "cancelled" {
			return
		}
		t.Status = "done"
		if err != nil {
			t.Status = "failed"
		}
	})
	if err != nil {
		return err
	}
	return changed
}

func (n *Network) receiveChat(ctx context.Context, peer string, body chat) any {
	if n.ReceiveChat == nil {
		return nil
	}
	if body.Title == "" {
		body.Title = chatTitle(body.Text)
	}
	id, err := wireuuid.New()
	if err != nil {
		return nil
	}
	var sender string
	_, err = n.store.update(func(d *document) error {
		f, known := d.Friends[peer]
		if !known {
			return errors.New("no friend with that code")
		}
		now := uint64(time.Now().UnixMilli())
		f.Seen = &now
		d.Friends[peer] = f
		sender = d.name(peer, body.Name)
		return nil
	})
	if err != nil {
		return nil
	}
	session, err := n.ReceiveChat(ctx, peer, sender, body.Title, body.Text)
	if err != nil {
		return nil
	}
	_, err = n.store.withDocuments(false, func(*document) error {
		n.store.transfers = append(n.store.transfers, transfer{ID: id, Direction: "incoming", PeerID: peer, PeerName: body.Name, Title: body.Title, Note: &body.Text, Status: "done", SessionID: session})
		return nil
	})
	if err != nil {
		return nil
	}
	return "Ack"
}
