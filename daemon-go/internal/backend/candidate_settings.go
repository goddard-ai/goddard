package backend

import (
	"context"
	"encoding/json"
	"errors"
	"sync"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

// CandidateSettingsBackend serves settings for desktop startup without
// migrating the document or absorbing credentials.
type CandidateSettingsBackend struct {
	Read        func() ([]byte, error)
	Write       func(current, proposed []byte) (json.RawMessage, error)
	Hub         *transport.Hub
	EvalLogPath string
	mu          sync.Mutex
	Fallback    transport.RequestBackend
}

func (b *CandidateSettingsBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if err := json.Unmarshal(fields["type"], &kind); err != nil {
		return nil, err
	}
	if kind != "getSettings" && kind != "updateSettings" && kind != "loadEvalUsage" && kind != "listIntegrations" {
		return b.Fallback.Handle(ctx, request, agent)
	}
	if agent != "" {
		return nil, errors.New("an agent credential may only run agent commands")
	}
	names := []string{"type"}
	if kind == "updateSettings" {
		names = append(names, "settings")
	}
	fields, err = exactObject(request.Command, names...)
	if err != nil {
		return nil, err
	}
	if kind == "loadEvalUsage" {
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{
			"type": "evalUsage", "stats": readEvalUsage(b.EvalLogPath),
		}})
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	raw, err := b.Read()
	if err != nil {
		return nil, err
	}
	if kind == "updateSettings" {
		if b.Write == nil || b.Hub == nil {
			return nil, errors.New("settings writes are unavailable")
		}
		updated, err := b.Write(raw, fields["settings"])
		if err != nil {
			return nil, err
		}
		_ = b.Hub.BroadcastSettingsChanged(updated, transport.SubscriptionFromContext(ctx))
		return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
	}
	if kind == "listIntegrations" {
		return integrationCatalogResponse(raw)
	}
	codec := storage.PartialDaemonSettingsCodec{}
	settings, err := codec.PublicDocument(raw)
	if err != nil {
		return nil, err
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "settings", "settings": settings}})
}
