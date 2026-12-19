package backend

import (
	"context"
	"encoding/json"
	"errors"
	"time"

	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
	"github.com/goddard-ai/goddard/daemon-go/internal/wireuuid"
)

// The fixture has no in-memory agent delivery scheduler; a production caller
// must coordinate this removal with that owner before publishing the queue.
func (b *FixtureMetadataBackend) cancelQueuedPrompt(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	if agent != "" {
		return nil, errors.New("an agent credential may only run agent commands")
	}
	fields, err := exactObject(request.Command, "type", "queuedMessageId")
	if err != nil {
		return nil, err
	}
	var id string
	if json.Unmarshal(fields["queuedMessageId"], &id) != nil {
		return nil, errors.New("invalid queued prompt identity")
	}
	task, err := wireuuid.Normalize(request.SessionID)
	if err != nil {
		return nil, err
	}
	if b.Sessions == nil || b.SaveGate == nil || b.Hub == nil {
		return nil, errors.New("task state coordination unavailable")
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	err = b.SaveGate(func(active map[string]string, commit func([]string, func() error) error) error {
		now := uint64(time.Now().Unix())
		if b.Now != nil {
			now = b.Now()
		}
		var queue []json.RawMessage
		if err := commit(nil, func() error {
			var err error
			queue, err = b.Sessions.CancelAgentQueuedPrompt(ctx, task, id, now)
			return err
		}); err != nil {
			return err
		}
		if runtime, ok := active[task]; ok {
			payload, err := json.Marshal(map[string]any{"messages": queue})
			if err != nil {
				return err
			}
			b.Hub.Emit(task, runtime, transport.DriverEvent{Kind: "queuedMessagesChanged", Payload: payload}, true)
		}
		return nil
	})
	if err != nil {
		return nil, err
	}
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}
