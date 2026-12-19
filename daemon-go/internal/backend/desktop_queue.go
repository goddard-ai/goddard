package backend

import (
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

func (b *FixtureMetadataBackend) setDesktopQueuedPrompt(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	if agent != "" {
		return nil, errors.New("queue edits require user authority")
	}
	fields, err := exactObject(request.Command, "type", "queuedMessageId", "message")
	if err != nil {
		return nil, err
	}
	var id string
	if json.Unmarshal(fields["queuedMessageId"], &id) != nil {
		return nil, errors.New("invalid queued prompt identity")
	}
	if b.Sessions == nil || b.SaveGate == nil {
		return nil, errors.New("task state coordination unavailable")
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	if err := b.SaveGate(func(_ map[string]string, commit func([]string, func() error) error) error {
		return commit(nil, func() error {
			return b.Sessions.SetDesktopQueuedPrompt(ctx, request.SessionID, id, fields["message"])
		})
	}); err != nil {
		return nil, err
	}
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}
