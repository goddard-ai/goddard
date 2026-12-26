package backend

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"slices"
	"strings"
	"sync"
	"time"
	"unicode"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

type pairedClient struct {
	ID        string `json:"id"`
	Name      string `json:"name"`
	Token     string `json:"token"`
	AddedAtMS uint64 `json:"added_at_ms"`
}

type pendingPair struct {
	ID        string `json:"requestId"`
	Name      string `json:"deviceName"`
	Transport string `json:"transport"`
	AtMS      uint64 `json:"atMs"`
	done      chan transport.PairDecision
	expires   time.Time
}

type PairingBackend struct {
	mu         sync.Mutex
	path, name string
	clients    []pairedClient
	pending    map[string]pendingPair
	hub        *transport.Hub
	Fallback   transport.RequestBackend
}

func OpenPairing(path, name string, hub *transport.Hub, fallback transport.RequestBackend) (*PairingBackend, error) {
	b := &PairingBackend{path: path, name: name, pending: make(map[string]pendingPair), hub: hub, Fallback: fallback}
	raw, err := os.ReadFile(path)
	if errors.Is(err, os.ErrNotExist) {
		return b, nil
	}
	if err != nil {
		return nil, err
	}
	var doc struct {
		Clients []pairedClient `json:"clients"`
	}
	if err := json.Unmarshal(raw, &doc); err != nil || doc.Clients == nil {
		return nil, errors.New("invalid paired-client document")
	}
	for _, client := range doc.Clients {
		if client.Token == "" {
			return nil, errors.New("invalid paired-client credential")
		}
		if _, err := wireuuid.Normalize(client.ID); err != nil {
			return nil, errors.New("invalid paired-client identity")
		}
	}
	b.clients = doc.Clients
	return b, nil
}

func (b *PairingBackend) Paired(token string) bool {
	b.mu.Lock()
	defer b.mu.Unlock()
	for _, client := range b.clients {
		if transport.TokenMatches(client.Token, token) {
			return true
		}
	}
	return false
}

func (b *PairingBackend) AgentTask(string) (string, bool) { return "", false }

func (b *PairingBackend) Pair(ctx context.Context, name string) transport.PairDecision {
	id, err := runtimeUUID()
	if err != nil {
		return transport.PairDecision{DeclineMessage: "pairing is unavailable"}
	}
	name = strings.Map(func(r rune) rune {
		if unicode.IsControl(r) {
			return ' '
		}
		return r
	}, name)
	runes := []rune(name)
	name = strings.TrimSpace(string(runes[:min(len(runes), 80)]))
	if name == "" {
		name = "unknown device"
	}
	now := time.Now()
	entry := pendingPair{ID: id, Name: name, Transport: "ws", AtMS: uint64(now.UnixMilli()),
		done: make(chan transport.PairDecision, 1), expires: now.Add(90 * time.Second)}
	b.mu.Lock()
	if len(b.pending) >= 8 {
		b.mu.Unlock()
		return transport.PairDecision{DeclineMessage: "too many pending pair requests; answer or wait out the open ones"}
	}
	b.pending[id] = entry
	b.publishLocked()
	b.mu.Unlock()
	timeout, cancel := context.WithDeadline(ctx, entry.expires)
	defer cancel()
	select {
	case decision := <-entry.done:
		return decision
	case <-timeout.Done():
		b.mu.Lock()
		defer b.mu.Unlock()
		select {
		case decision := <-entry.done:
			return decision
		default:
		}
		delete(b.pending, id)
		b.publishLocked()
		return transport.PairDecision{DeclineMessage: "pair request timed out"}
	}
}

func (b *PairingBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	kind := string(fields["type"])
	if kind != `"getPairing"` && kind != `"respondPairRequest"` && kind != `"revokePairedClient"` {
		return b.Fallback.Handle(ctx, request, agent)
	}
	if agent != "" {
		return nil, errors.New("pairing requires a desktop client")
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	switch kind {
	case `"getPairing"`:
		if _, err := exactObject(request.Command, "type"); err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "pairing", "state": b.stateLocked()}})
	case `"respondPairRequest"`:
		fields, err := exactObject(request.Command, "type", "requestId", "accept")
		if err != nil {
			return nil, err
		}
		var requestID string
		var accept *bool
		if json.Unmarshal(fields["requestId"], &requestID) != nil || json.Unmarshal(fields["accept"], &accept) != nil || accept == nil {
			return nil, errors.New("invalid pair response")
		}
		requestID, err = wireuuid.Normalize(requestID)
		if err != nil {
			return nil, err
		}
		entry, found := b.pending[requestID]
		if !found || !time.Now().Before(entry.expires) {
			return nil, errors.New("no pending pair request with that id")
		}
		decision := transport.PairDecision{DeclineMessage: "pair request declined"}
		if *accept {
			clientID, err := runtimeUUID()
			if err != nil {
				return nil, err
			}
			tokenID, err := runtimeUUID()
			if err != nil {
				return nil, err
			}
			token := strings.ReplaceAll(tokenID, "-", "")
			clients := append(slices.Clone(b.clients), pairedClient{ID: clientID, Name: entry.Name, Token: token, AddedAtMS: uint64(time.Now().UnixMilli())})
			if err := b.saveLocked(clients); err != nil {
				return nil, err
			}
			decision = transport.PairDecision{Granted: true, Token: token, DaemonName: b.name}
		}
		delete(b.pending, requestID)
		entry.done <- decision
	case `"revokePairedClient"`:
		fields, err := exactObject(request.Command, "type", "clientId")
		if err != nil {
			return nil, err
		}
		var id string
		if err := json.Unmarshal(fields["clientId"], &id); err != nil {
			return nil, err
		}
		id, err = wireuuid.Normalize(id)
		if err != nil {
			return nil, err
		}
		clients := slices.DeleteFunc(slices.Clone(b.clients), func(client pairedClient) bool { return client.ID == id })
		if len(clients) == len(b.clients) {
			return nil, errors.New("no paired client with that id")
		}
		if err := b.saveLocked(clients); err != nil {
			return nil, err
		}
	}
	b.publishLocked()
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}

func (b *PairingBackend) saveLocked(clients []pairedClient) error {
	raw, err := json.Marshal(map[string]any{"clients": clients})
	if err != nil {
		return err
	}
	if err := storage.SavePairedClientDocument(b.path, raw); err != nil {
		return err
	}
	b.clients = clients
	return nil
}

func (b *PairingBackend) stateLocked() map[string]any {
	pending := make([]pendingPair, 0, len(b.pending))
	for _, entry := range b.pending {
		pending = append(pending, entry)
	}
	clients := make([]map[string]any, 0, len(b.clients))
	for _, client := range b.clients {
		clients = append(clients, map[string]any{"clientId": client.ID, "name": client.Name, "addedAtMs": client.AddedAtMS})
	}
	return map[string]any{"pending": pending, "clients": clients}
}

func (b *PairingBackend) publishLocked() {
	if b.hub != nil {
		raw, _ := json.Marshal(b.stateLocked())
		b.hub.BroadcastPairingChanged(raw)
	}
}
