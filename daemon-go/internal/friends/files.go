package friends

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"time"
	"unicode"

	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type offer struct {
	Name     string  `json:"name"`
	FileName string  `json:"file_name"`
	Title    *string `json:"title"`
	Size     uint64  `json:"size"`
	Note     *string `json:"note"`
	Ticket   string  `json:"ticket"`
}

func linkComponent(name, fallback string) string {
	name = strings.Map(func(r rune) rune {
		if r == '/' || r == '\\' || unicode.IsControl(r) {
			return '-'
		}
		return r
	}, name)
	chars := []rune(strings.TrimLeft(strings.TrimSpace(name), "."))
	name = strings.TrimRightFunc(string(chars[:min(len(chars), 60)]), unicode.IsSpace)
	if name == "" {
		return fallback
	}
	return name
}

func (e *endpoint) release(id string) {
	ctx, cancel := context.WithTimeout(e.ctx, 5*time.Second)
	defer cancel()
	_ = e.post(ctx, row{"op": "release", "transfer": id})
}

func (s *Store) contact(peer string) (friend, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	var d document
	if err := read(filepath.Join(s.Dir, "friends.json"), &d); err != nil {
		return friend{}, err
	}
	f, ok := d.Friends[peer]
	if !ok {
		return friend{}, errors.New("no friend with that code")
	}
	return f, nil
}

func (n *Network) SendFile(ctx context.Context, peer, path string, title, note *string) error {
	if _, err := n.store.contact(peer); err != nil {
		return err
	}
	if !filepath.IsAbs(path) {
		return errors.New("expected an absolute file path")
	}
	info, err := os.Lstat(path)
	if err != nil {
		return err
	}
	if !info.IsDir() && !info.Mode().IsRegular() {
		return errors.New("expected a regular file or directory")
	}
	id, err := wireuuid.New()
	if err != nil {
		return err
	}
	ep, err := n.endpoint()
	if err != nil {
		return err
	}
	prepared, err := ep.call(ctx, row{"op": "provide", "transfer": id, "path": path})
	if err != nil {
		ep.release(id)
		return err
	}
	file := filepath.Base(path)
	label := file
	if title != nil && strings.TrimSpace(*title) != "" {
		label = *title
	} else {
		title = nil
	}
	body := offer{FileName: file, Title: title, Note: note, Ticket: prepared.Ticket, Size: prepared.Size}
	lifetime, stop := context.WithTimeout(ep.ctx, 15*time.Minute)
	_, err = n.store.withDocuments(false, func(d *document) error {
		f, ok := d.Friends[peer]
		if !ok {
			return errors.New("no friend with that code")
		}
		body.Name = d.DisplayName
		n.store.transfers = append(n.store.transfers, transfer{ID: id, PeerID: peer, PeerName: f.Name, Direction: "outgoing", Title: label, FileName: file, Note: note, Status: "transferring", Total: prepared.Size, ticket: body.Ticket, stop: stop})
		return nil
	})
	if err != nil {
		stop()
		ep.release(id)
		return err
	}
	go func() {
		<-lifetime.Done()
		ep.release(id)
		_ = n.store.updateTransfer(id, func(t *transfer) {
			t.stop = nil
			if t.Status == "transferring" {
				t.Status = "failed"
			}
		})
	}()
	send, cancel := context.WithTimeout(ctx, 60*time.Second)
	defer cancel()

	reply, err := n.exchange(send, peer, row{"Offer": body})
	if err == nil && string(reply) != `"OfferAccept"` {
		err = errors.New("file offer declined")
	}
	if err != nil {
		stop()
		_ = n.store.updateTransfer(id, func(t *transfer) {
			if t.Status == "transferring" {
				t.Status = "failed"
			}
			if t.Status == "done" {
				err = nil
			}
		})
	}
	return err
}

func (n *Network) receiveDone(peer, ticket string) any {
	_, err := n.store.update(func(d *document) error {
		f, ok := d.Friends[peer]
		if !ok {
			return errors.New("no friend with that code")
		}
		now := uint64(time.Now().UnixMilli())
		f.Seen = &now
		d.Friends[peer] = f
		for i := range n.store.transfers {
			t := &n.store.transfers[i]
			if ticket != "" && t.ticket == ticket && t.PeerID == peer && t.Direction == "outgoing" && t.Status != "cancelled" && t.Status != "done" {
				t.Status = "done"
				t.Done = t.Total
				t.ticket = ""
				if t.stop != nil {
					t.stop()
				}
				break
			}
		}
		return nil
	})
	if err != nil {
		return nil
	}
	return "Ack"
}

func (n *Network) receiveOffer(ctx context.Context, peer string, o offer) any {
	if n.ReceiveFile == nil || o.Ticket == "" {
		return "OfferDecline"
	}
	id, err := wireuuid.New()
	if err != nil {
		return "OfferDecline"
	}
	title := o.FileName
	if o.Title != nil && *o.Title != "" {
		title = *o.Title
	}
	download, cancel := context.WithCancel(ctx)
	t := transfer{ID: id, PeerID: peer, PeerName: o.Name, Direction: "incoming", Title: title, FileName: linkComponent(o.FileName, "files"), Note: o.Note, Status: "transferring", Total: o.Size, stop: cancel}
	var name string
	_, err = n.store.update(func(d *document) error {
		f, ok := d.Friends[peer]
		if !ok {
			return errors.New("no friend with that code")
		}
		now := uint64(time.Now().UnixMilli())
		f.Seen = &now
		d.Friends[peer] = f
		name = d.name(peer, o.Name)
		n.store.transfers = append(n.store.transfers, t)
		return nil
	})
	if err != nil {
		cancel()
		return "OfferDecline"
	}
	n.downloads.Add(1)
	go func() {
		defer n.downloads.Done()
		defer cancel()
		dest, session, err := n.download(download, t, name, o.Ticket)
		_ = n.store.updateTransfer(id, func(item *transfer) {
			item.stop = nil
			if item.Status == "cancelled" {
				return
			}
			if err != nil {
				item.Status = "failed"
				return
			}
			item.Status = "done"
			item.Done = item.Total
			item.DestDir = dest
			item.SessionID = session
			syncTransferLink(n.store.LinksDir, name, *item)
		})
	}()
	return "OfferAccept"
}

func (n *Network) download(ctx context.Context, t transfer, name, ticket string) (string, string, error) {
	ep, err := n.endpoint()
	if err != nil {
		return "", "", err
	}
	parent := filepath.Join(n.store.Dir, "transfers")
	if err = os.MkdirAll(parent, 0700); err != nil {
		return "", "", err
	}
	dir := filepath.Join(parent, t.ID)
	if err = os.Mkdir(dir, 0700); err != nil {
		return "", "", err
	}
	path := filepath.Join(dir, t.FileName)
	defer ep.release(t.ID)
	_, err = ep.callProgress(ctx, row{"op": "fetch", "transfer": t.ID, "peer": t.PeerID, "ticket": ticket, "target": path}, func(done uint64) {
		_ = n.store.updateTransfer(t.ID, func(item *transfer) {
			if item.Status == "transferring" {
				item.Done = min(item.Total, done)
			}
		})
	})
	if err != nil {
		return "", "", err
	}
	if _, err = n.store.contact(t.PeerID); err != nil {
		return "", "", err
	}
	session, err := n.ReceiveFile(ctx, t.PeerID, name, t.Title, path, t.Note, t.Total)
	if err != nil {
		return "", "", err
	}
	// A lost courtesy receipt must not hide an already verified delivery.
	notify, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	_, _ = n.exchange(notify, t.PeerID, row{"TransferDone": row{"ticket": ticket}})
	return dir, session, nil
}
