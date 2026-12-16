package backend

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"

	"github.com/goddard-ai/goddard/daemon-go/internal/storage"
	"github.com/goddard-ai/goddard/daemon-go/internal/transport"
)

// ComposerDraftBackend serves daemon-owned draft storage. Enabled is supplied
// by the daemon settings owner; the experimental fixture opts in explicitly.
type ComposerDraftBackend struct {
	Store    *storage.ComposerDraftStore
	Enabled  func(context.Context) bool
	Fallback transport.RequestBackend
}

func (b *ComposerDraftBackend) Handle(ctx context.Context, request transport.Request, agent string) (json.RawMessage, error) {
	fields, err := commandFields(request.Command, false)
	if err != nil {
		return nil, err
	}
	var kind string
	if json.Unmarshal(fields["type"], &kind) != nil {
		return nil, errors.New("invalid command type")
	}
	if kind != "loadComposerDrafts" && kind != "saveComposerDrafts" && kind != "applyComposerDraftChanges" {
		if b.Fallback == nil {
			return nil, errors.New("command is not implemented")
		}
		return b.Fallback.Handle(ctx, request, agent)
	}
	names := []string{"type"}
	if kind == "saveComposerDrafts" {
		names = append(names, "drafts", "generation")
	} else if kind == "applyComposerDraftChanges" {
		names = append(names, "changes")
	}
	fields, err = exactObject(request.Command, names...)
	if err != nil {
		return nil, err
	}
	if agent != "" {
		return nil, errors.New("an agent credential may only run agent commands")
	}
	if b.Store == nil || b.Enabled == nil {
		return nil, errors.New("composer drafts backend is not initialized")
	}
	if !b.Enabled(ctx) {
		return nil, errors.New("composer drafts experiment is disabled")
	}
	switch kind {
	case "loadComposerDrafts":
		drafts, err := b.Store.Load()
		if err != nil {
			return nil, err
		}
		return json.Marshal(map[string]any{"status": "ok", "payload": map[string]any{"type": "composerDrafts", "drafts": drafts}})
	case "saveComposerDrafts":
		var generation *uint64
		if json.Unmarshal(fields["generation"], &generation) != nil || generation == nil || len(bytes.TrimSpace(fields["drafts"])) == 0 {
			return nil, errors.New("invalid composer draft snapshot")
		}
		if err := b.Store.Save(fields["drafts"], *generation); err != nil {
			return nil, err
		}
	case "applyComposerDraftChanges":
		if err := b.Store.Apply(fields["changes"]); err != nil {
			return nil, err
		}
	}
	return json.RawMessage(`{"status":"ok","payload":{"type":"ack"}}`), nil
}
