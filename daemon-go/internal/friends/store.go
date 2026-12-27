// Package friends owns the daemon's local friend identity and sharing documents.
package friends

import (
	"crypto/ed25519"
	"encoding/hex"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
)

type Store struct {
	feeds            map[*sessionFeed]struct{}
	gitMu            sync.Mutex
	LinksDir         string
	transfers        []transfer
	probes           map[string]probe
	Dir, DefaultName string
	Publish          func(json.RawMessage)
	mu               sync.Mutex
	code             string
}

func (s *Store) identity() (string, error) {
	if s.code != "" {
		return s.code, nil
	}
	path := filepath.Join(s.Dir, "friends-identity.key")
	seed, err := os.ReadFile(path)
	if errors.Is(err, os.ErrNotExist) {
		_, key, generateErr := ed25519.GenerateKey(nil)
		if generateErr != nil {
			return "", generateErr
		}
		// A competing first launch must never replace a key already advertised.
		if err = install(path, key.Seed(), true); err != nil && !errors.Is(err, os.ErrExist) {
			return "", err
		}
		seed, err = os.ReadFile(path)
	}
	if err != nil {
		return "", err
	}
	if len(seed) != ed25519.SeedSize {
		return "", errors.New("corrupt identity key")
	}
	public := ed25519.NewKeyFromSeed(seed).Public().(ed25519.PublicKey)
	s.code = "gfr-" + hex.EncodeToString(public)
	return s.code, nil
}

func install(path string, data []byte, exclusive bool) error {
	dir := filepath.Dir(path)
	if err := os.MkdirAll(dir, 0700); err != nil {
		return err
	}
	f, err := os.CreateTemp(dir, ".friends-*")
	if err != nil {
		return err
	}
	defer os.Remove(f.Name())
	_, err = f.Write(data)
	closeErr := f.Close()
	if err != nil {
		return err
	}
	if closeErr != nil {
		return closeErr
	}
	if exclusive {
		return os.Link(f.Name(), path)
	}
	return os.Rename(f.Name(), path)
}

type document struct {
	DisplayName string            `json:"display_name"`
	Friends     map[string]friend `json:"friends"`
	Requests    []request         `json:"requests"`
}
type friend struct {
	Name     string  `json:"name"`
	Node     string  `json:"node_id"`
	Added    uint64  `json:"added_at_ms"`
	Seen     *uint64 `json:"last_seen_ms"`
	Nickname *string `json:"nickname,omitempty"`
}
type request struct {
	Name     string `json:"name"`
	Node     string `json:"node_id"`
	Incoming bool   `json:"incoming"`
	At       uint64 `json:"at_ms"`
}

func (d document) name(peer, fallback string) string {
	f := d.Friends[peer]
	if f.Nickname != nil && *f.Nickname != "" {
		return *f.Nickname
	}
	if f.Name != "" {
		return f.Name
	}
	if fallback != "" {
		return fallback
	}
	return "friend"
}

func read(path string, v any) error {
	raw, err := os.ReadFile(path)
	if errors.Is(err, os.ErrNotExist) {
		return nil
	}
	if err != nil {
		return err
	}
	return json.Unmarshal(raw, v)
}

func (s *Store) State() (json.RawMessage, error) { return s.update(nil) }

func (s *Store) SetDisplayName(name string) error {
	_, err := s.update(func(d *document) error {
		d.DisplayName = strings.TrimSpace(name)
		if d.DisplayName == "" {
			d.DisplayName = s.DefaultName
		}
		return nil
	})
	return err
}

func (s *Store) Withdraw(node string) error {
	_, err := s.update(func(d *document) error {
		before := len(d.Requests)
		d.Requests = slices.DeleteFunc(d.Requests, func(r request) bool { return !r.Incoming && r.Node == node })
		if len(d.Requests) == before {
			return errors.New("no outgoing request to that code")
		}
		return nil
	})
	return err
}

func (s *Store) update(change func(*document) error) (json.RawMessage, error) {
	return s.withDocuments(true, change)
}

func (s *Store) withDocuments(persist bool, change func(*document) error) (json.RawMessage, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	var d document
	var p projects
	path := filepath.Join(s.Dir, "friends.json")
	if err := read(path, &d); err != nil {
		return nil, err
	}
	if err := read(filepath.Join(s.Dir, "share.json"), &p); err != nil {
		return nil, err
	}
	if d.DisplayName == "" {
		d.DisplayName = s.DefaultName
	}
	if d.Friends == nil {
		d.Friends = map[string]friend{}
	}
	if d.Requests == nil {
		d.Requests = []request{}
	}
	if change == nil {
		if _, err := s.identity(); err != nil {
			return nil, err
		}
	} else {
		if err := change(&d); err != nil {
			return nil, err
		}
		if persist {
			raw, err := json.MarshalIndent(d, "", "  ")
			if err != nil {
				return nil, err
			}
			if err = install(path, raw, false); err != nil {
				return nil, err
			}
			s.revokeFeeds(d, p)
		}
	}
	raw, err := json.Marshal(s.snapshot(d, p))
	if err == nil && change != nil && s.Publish != nil {
		s.Publish(raw)
	}
	return raw, err
}

func (s *Store) Remove(peer string) error {
	s.gitMu.Lock()
	defer s.gitMu.Unlock()
	_, err := s.update(func(d *document) error {
		if _, ok := d.Friends[peer]; !ok {
			return errors.New("no friend with that code")
		}
		delete(d.Friends, peer)
		delete(s.probes, peer)
		return nil
	})
	return err
}

// SetNickname returns the new local label. The peer's reported name stays
// intact so clearing the override restores it without a network round trip.
func (s *Store) SetNickname(peer, nickname string) (string, error) {
	label := strings.TrimSpace(nickname)
	_, err := s.update(func(d *document) error {
		f, ok := d.Friends[peer]
		if !ok {
			return errors.New("no friend with that code")
		}
		if label == "" {
			f.Nickname = nil
			label = f.Name
		} else {
			f.Nickname = &label
		}
		d.Friends[peer] = f
		return nil
	})
	if err == nil && s.LinksDir != "" {
		s.mu.Lock()
		defer s.mu.Unlock()
		for _, item := range s.transfers {
			if item.PeerID == peer {
				syncTransferLink(s.LinksDir, label, item)
			}
		}
	}
	return label, err
}
