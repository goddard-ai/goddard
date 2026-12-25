package backend

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

// SettingsReadBackend projects settings for desktop startup without
// migrating the document or absorbing credentials.
type SettingsReadBackend struct {
	Read     func() ([]byte, error)
	Fallback transport.RequestBackend
}

func (b *SettingsReadBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if err := json.Unmarshal(fields["type"], &kind); err != nil {
		return nil, err
	}
	if kind != "getSettings" {
		return b.Fallback.Handle(ctx, request, agent)
	}
	if agent != "" {
		return nil, errors.New("an agent credential may only run agent commands")
	}
	if _, err := exactObject(request.Command, "type"); err != nil {
		return nil, err
	}
	raw, err := b.Read()
	if err != nil {
		return nil, err
	}
	codec := storage.PartialDaemonSettingsCodec{}
	settings, err := codec.PublicDocument(raw)
	if err != nil {
		return nil, err
	}
	return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "settings", "settings": settings}})
}
